package org.licash.wallet.ui

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material3.Icon
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.licash.core.Activity
import org.licash.core.Balance
import org.licash.core.BearerItem
import org.licash.core.BearerQuote
import org.licash.core.ContractQuote
import org.licash.core.ExtraCode
import org.licash.core.FeesRaised
import org.licash.core.Holding
import org.licash.core.InvoiceQuote
import org.licash.core.Kind
import org.licash.core.LicashException
import org.licash.core.LnurlPay
import org.licash.core.PayQuote
import org.licash.core.PayoutQuote
import org.licash.core.PayoutRange
import org.licash.core.Scanned
import org.licash.core.SendableCoin
import org.licash.core.State
import org.licash.core.usualFeeMsat
import org.licash.wallet.ALREADY_RECEIVED
import org.licash.wallet.alreadyReceived
import org.licash.wallet.Engine
import org.licash.wallet.Ui
import org.licash.wallet.explain
import org.licash.wallet.compared
import org.licash.wallet.msat
import org.licash.wallet.msatFeeOf
import org.licash.wallet.host
import org.licash.wallet.isLicashCode
import org.licash.wallet.isReceiptText
import org.licash.wallet.notOfferedWords
import org.licash.wallet.CHECKING_RECEIPT
import org.licash.wallet.ENTER_AMOUNT
import org.licash.wallet.ReceiptAnswer
import org.licash.wallet.ReceiptHub
import org.licash.wallet.ReceiptRequest
import org.licash.wallet.receiptAllowed
import org.licash.wallet.receiptHub
import org.licash.wallet.signedWhy
import org.licash.wallet.noHub
import org.licash.wallet.noPayout
import org.licash.wallet.contractEndsSoonSaid
import org.licash.wallet.nearestAllowed
import org.licash.wallet.payoutFailedSaid
import org.licash.wallet.payoutLeastSaid
import org.licash.wallet.payoutRangeSaid
import org.licash.wallet.sat
import org.licash.wallet.satToMsat
import org.licash.wallet.share
import org.licash.wallet.sharePayment
import org.licash.wallet.sharePaymentText

/** Amounts in msat, as notes count, but those of payouts on Bitcoin, in sat. */
private sealed interface Step {
    data object Looking : Step
    /** A code to pay in notes, with the `reference` and `memo` it carries, if any. */
    data class Paying(
        val code: String,
        val asked: ULong?,
        val visit: Boolean = false,
        val reference: String? = null,
        val memo: String? = null,
    ) : Step
    data object Planning : Step
    /** A signed receipt's text, read and reviewed: an invoice to pay, a payment to accept, or a receipt to verify. */
    data class Receipt(val text: String) : Step
    /** Swapping through `provider`, named `through`, if chosen. */
    data class Review(
        val code: String,
        val amount: ULong?,
        val quote: PayQuote,
        val provider: String? = null,
        val through: String? = null,
        val all: Boolean = false,
    ) : Step
    data class Visit(val code: String, val asked: ULong?, val reference: String? = null, val memo: String? = null) : Step
    data class Invoice(val text: String, val quote: InvoiceQuote, val address: String? = null) : Step
    /** A Lightning Address or LNURL, what it takes known: how much, to choose. */
    data class Lnurl(val pay: LnurlPay) : Step
    data class Address(val address: String) : Step
    data class Payout(val quote: PayoutQuote, val asked: ULong? = null) : Step
    /** Working on `doing`, said as the stage it is in. */
    data class Busy(val doing: String) : Step
    data object Quoting : Step
    data class PayingOut(val amount: ULong, val depth: UInt, val activity: Activity? = null) : Step
    /** To the code `code`, if one; `kept` at its hub for the payee to collect. */
    data class Sent(val amount: ULong, val handover: String?, val code: String? = null, val kept: Boolean = false) : Step
    data class Paid(val amount: ULong, val fee: ULong) : Step
    /** Under way: its `activity` if known, else the swap it waits for, found in the history. */
    data class Later(val activity: Activity? = null) : Step
    /** What came in, `amount` as it was, and what taking it cost, `fee`. */
    data class Received(val amount: ULong, val title: String = "Received", val fee: ULong = 0uL) : Step
    /** A bearer note made: its code to hand over. */
    data class BearerMade(val item: BearerItem) : Step
    /** A bearer note read, to take, or take back if made here. */
    data class TakeBearer(val note: Scanned.Bearer) : Step
    /** A small code read, the note it points to on `relays`, not fetched yet: fetching tells them this device's address. */
    data class BearerDrop(val relays: List<String>, val text: String) : Step
    /** A payment handed over that the wallet holds already: said plainly, not as a failure. */
    data object AlreadyHeld : Step
    data class Trust(val payment: String, val hub: String) : Step
    /** A provider's fee risen since its quote: `requote` to see the new price. */
    class FeeRose(val agreed: ULong, val asked: ULong, val requote: () -> Unit) : Step
    /** A hub charging more than agreed, in the way of a payment: made `again` once approved. */
    class Approve(val raised: FeesRaised, val again: () -> Unit) : Step
    /** Failed as `why` says; `raw`, the core's own reason, is shown in Advanced only, and `again`, if any, is what Try again does. */
    class Failed(
        val why: String,
        val title: String = "Couldn't pay",
        val raw: String? = null,
        val again: (() -> Unit)? = null,
        val coin: CoinTarget? = null,
    ) : Step

    /**
     * The amount `asked` is outside what providers pay out: `range` said,
     * `nearest` allowed offered instead, if the notes held pay it; `coin`,
     * a coin sent whole to the address instead, if one can.
     */
    data class OutsideRange(
        val range: PayoutRange,
        val address: String,
        val asked: ULong?,
        val nearest: ULong?,
        val coin: CoinTarget? = null,
    ) : Step

    /** The contract at `hub` ends too soon for the payout: renewed first. */
    data class ContractEnds(val hub: String) : Step
    /** A note the hub of a payment would not carry: paid without it if the user says. */
    data class NoNote(val code: String, val amount: ULong?, val hub: String, val maxFee: ULong) : Step

    /**
     * Too little to pay with, but bitcoin held or on its way, not in the
     * balance yet: added now if `addable`, or protected first if `offered`.
     */
    data class AddFirst(val why: String, val addable: Boolean, val offered: Boolean, val coin: CoinTarget? = null) : Step

    /** Too little to pay with, and nothing held at all. */
    data class NothingYet(val why: String) : Step

    /** No provider pays an address out, but a coin held onchain can be sent whole to it, from here. */
    data class CoinsInstead(val coin: CoinTarget) : Step

    /** A coin on Bitcoin of `amount` being added to the balance. */
    data class Adding(val amount: ULong) : Step
}

/**
 * Scan or paste: a code to pay, or a payment handed over to take; with
 * `cashOut`, a hub, a Bitcoin address to pay notes there out to, as much
 * as chosen: all of them, or `cashOutAmount` as suggested.
 * `ownAddress`, if `link` pays this wallet's own address, is shown so.
 */
@Composable
fun Send(
    engine: Engine,
    ui: Ui,
    link: String?,
    cashOut: String? = null,
    ownAddress: String? = null,
    cashOutAmount: ULong? = null,
    toReceive: (() -> Unit)? = null,
    // A hub's page, where a contract is renewed.
    toHub: ((String) -> Unit)? = null,
    // A payment under way, opened to follow it.
    progress: ((Activity) -> Unit)? = null,
    // Only a bearer note to take: scanned or pasted, no paying and no making.
    bearerOnly: Boolean = false,
    back: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val clipboard = LocalClipboard.current
    // What was typed in the first step's field.
    var typed by rememberSaveable { mutableStateOf("") }
    // Opened with a link: no camera to start.
    var step by remember { mutableStateOf<Step>(if (link == null) Step.Looking else Step.Busy(READING)) }
    // What the core waits on, as it comes to it, while a step does.
    val stages = rememberActionProgress()
    var empty by remember { mutableStateOf(false) }
    var scanning by remember { mutableStateOf(false) }
    // A static Licash code paid only with a receipt the recipient signs: asked for, off unless turned on.
    var signed by remember { mutableStateOf<SignedPayment?>(null) }
    var cameraDenied by remember { mutableStateOf(false) }
    // The first step's other mode: bearer notes, in place of paying someone.
    var bearerMode by rememberSaveable { mutableStateOf(false) }
    BackHandler(enabled = scanning && step == Step.Looking && !bearerMode) { scanning = false }
    // Protection offered, the balance being too little to pay.
    var protecting by remember { mutableStateOf(false) }
    // None offered unasked yet (looked for now and then, or declined): a
    // hub's quote asked once too little is held, so a vault comes first
    // whenever one takes a coin held.
    var quoted by remember { mutableStateOf<ContractQuote?>(null) }
    val offer = (ui.offer ?: quoted)?.takeIf { ui.opening == null }
    if (protecting && offer != null) {
        OfferSheet(engine, offer) {
            protecting = false
            back()
        }
    }
    // Moving a coin to Licash, the one she chooses of those held.
    var movingCoin by remember { mutableStateOf(false) }
    var heldCoins by remember { mutableStateOf<List<SendableCoin>>(emptyList()) }
    if (movingCoin) {
        MoveCoinSheet(engine, ui, heldCoins, dismiss = { movingCoin = false }) {
            movingCoin = false
            // Its progress page, if this screen can open one, else told it is being added.
            progress?.invoke(it) ?: run { step = Step.Adding(it.amountMsat) }
        }
    }
    // A coin sent whole to the address of a payout Licash could not make.
    var coinTarget by remember { mutableStateOf<CoinTarget?>(null) }
    coinTarget?.let { target ->
        SendCoinInstead(engine, target, dismiss = { coinTarget = null }) {
            coinTarget = null
            back()
        }
    }
    signed?.let { payment ->
        SignedSend(engine, payment, close = { signed = null }, leave = { signed = null; back() })
    }
    // What providers pay out to the address being paid, once known: said on the amount step.
    var addressRange by remember { mutableStateOf<PayoutRange?>(null) }
    val addressing = (step as? Step.Address)?.address
    LaunchedEffect(addressing) {
        addressRange = addressing?.let { engine.payoutRange(it, cashOut).getOrNull() }
    }
    // This wallet's own address, once cashing out to it.
    var own by remember { mutableStateOf(ownAddress) }
    // A note for the payee of a code, and whether to tell them who paid.
    var note by remember { mutableStateOf("") }
    var shareCode by remember { mutableStateOf(false) }
    // Which: 0 the wallet's own, else an extra code's number.
    var shareAs by remember { mutableStateOf(0u) }
    var codes by remember { mutableStateOf<List<ExtraCode>>(emptyList()) }
    LaunchedEffect(Unit) { codes = engine.codes().getOrDefault(emptyList()) }

    // Too little to pay with: protection offered first, if a coin pays for
    // one, its rest joining the balance; else bitcoin held or coming, to
    // open, or nothing held, to receive; else why.
    fun tooLittle(e: Throwable, title: String = "Couldn't pay", coin: CoinTarget? = null): Step {
        val b = ui.balance
        val why = listOfNotNull(explain(e), heldBack(e is LicashException.Insufficient, b.reserved)).joinToString(" ")
        val bitcoin = satToMsat(b.onchain + b.moving + b.opening) + ui.incoming.sumOf { it.amountMsat }
        val addable = addable(b, ui.opening != null)
        return when (lack(e is LicashException.Insufficient, noHub(e), b.notesMsat, bitcoin, ui.offer != null)) {
            Lack.OFFER -> Step.AddFirst(why, addable, offered = true, coin = coin)
            Lack.BITCOIN -> Step.AddFirst(why, addable, offered = false, coin = coin)
            Lack.NOTHING -> Step.NothingYet(why)
            Lack.OTHER -> Step.Failed(why, title, coin = coin)
        }
    }

    suspend fun taking(payment: String, trust: Boolean): Step =
        engine.receive(payment, trust).fold(
            { Step.Received(it.amountMsat, fee = it.feeMsat) },
            { e ->
                when (e) {
                    is LicashException.UnknownHub -> Step.Trust(payment, e.url)
                    else -> if (alreadyReceived(e)) Step.AlreadyHeld else Step.Failed(explain(e), "Couldn't receive")
                }
            },
        )

    fun take(payment: String, trust: Boolean) {
        step = Step.Busy("Receiving it")
        scope.launch(stages.begin()) { step = taking(payment, trust) }
    }

    fun makeBearer(amount: ULong) {
        step = Step.Busy("Making the note")
        scope.launch(stages.begin()) {
            step = engine.makeBearer(null, amount).fold(
                { Step.BearerMade(it) },
                { e -> if (e is LicashException.Pending) Step.Later() else tooLittle(e, "Couldn't make it") },
            )
        }
    }

    // Trusting its hub, if it is not: said in the step, and agreed to by tapping.
    fun takeBearer(note: Scanned.Bearer) {
        step = Step.Busy("Taking the note")
        scope.launch(stages.begin()) {
            step = engine.takeBearer(note.text, !note.trusted).fold(
                { Step.Received(it.amountMsat, if (note.madeHere) "Taken back" else "Received", it.feeMsat) },
                { e -> Step.Failed(explain(e), "Couldn't take it") },
            )
        }
    }

    // Fetched from the relays only once agreed to, then taken as any bearer note read.
    fun fetchBearer(drop: Step.BearerDrop) {
        step = Step.Busy("Fetching the note")
        scope.launch(stages.begin()) {
            step = engine.openBearerDrop(drop.text).fold(
                { if (it is Scanned.Bearer) Step.TakeBearer(it) else Step.Failed("This is not a bearer note.", "Not a bearer note") },
                { Step.Failed(explain(it), "Couldn't fetch it") },
            )
        }
    }

    suspend fun quoting(address: String, amount: ULong?): Step {
        step = Step.Quoting
        return engine.payoutQuote(address, amount, cashOut).fold(
            { Step.Payout(it, amount) },
            { e ->
                // An amount outside what providers pay out: said with the range, the nearest the notes held pay to send instead.
                val said = e as? LicashException.OutsideRange
                val held = if (said != null || noPayout(e)) engine.payoutRange(address, cashOut).getOrNull() else null
                val range = said?.let { PayoutRange(it.least, it.most) } ?: held
                val nearest = nearestAllowed(amount, held)
                // The coins held onchain can still be sent, one at a time, to this very address, whatever stops Licash paying it:
                // an amount outside what providers pay, no provider or no notes to pay it from, or too little in the balance.
                val coins = if (cashOut == null && coinFallback(e)) engine.sendableCoins().getOrDefault(emptyList()).size else 0
                val coin = CoinTarget(address, amount).takeIf { coins > 0 }
                if (e is LicashException.ContractEndsSoon) Step.ContractEnds(e.hub)
                else if (range != null && (said != null || nearest != null)) Step.OutsideRange(range, address, amount, nearest, coin)
                else if (coin != null && coinsInstead(e, coins)) Step.CoinsInstead(coin)
                else tooLittle(e, "Can't send onchain", coin)
            },
        )
    }

    fun quote(address: String, amount: ULong?) {
        scope.launch(stages.begin()) { step = quoting(address, amount) }
    }

    // An invoice of `amount` asked of the payee's service, then quoted as any.
    suspend fun invoicing(pay: LnurlPay, amount: ULong): Step {
        step = Step.Quoting
        val invoice = engine.lnurlInvoice(pay, amount).getOrElse { return Step.Failed(explain(it)) }
        val address = pay.payee.takeIf { '@' in it }
        return engine.invoiceQuote(invoice).fold({ Step.Invoice(invoice, it, address) }, { tooLittle(it) })
    }

    // What it takes asked first: an amount to choose, unless it takes one only.
    suspend fun asking(text: String): Step {
        val pay = engine.lnurlPay(text).getOrElse { return Step.Failed(explain(it), "Can't pay this") }
        return if (pay.minMsat == pay.maxMsat) invoicing(pay, pay.minMsat) else Step.Lnurl(pay)
    }

    fun read(text: String) {
        signed = null
        if (cashOut == null && !bearerOnly && isReceiptText(text)) {
            step = Step.Receipt(text.trim())
            return
        }
        step = Step.Busy(READING)
        scope.launch(stages.begin()) {
            step = engine.scanned(text).fold(
                { scanned ->
                    when {
                        // Cashing out: to an address, nothing else, as much as chosen.
                        cashOut != null -> when (scanned) {
                            is Scanned.Bitcoin -> when (val asked = scanned.amount) {
                                null -> Step.Address(scanned.address)
                                else -> quoting(scanned.address, asked)
                            }
                            else -> Step.Failed("To cash out, scan or paste an onchain address.", "Not an onchain address")
                        }
                        // Taking a bearer note: nothing else is read.
                        bearerOnly -> when (scanned) {
                            is Scanned.Bearer -> Step.TakeBearer(scanned)
                            is Scanned.BearerDrop -> Step.BearerDrop(scanned.relays, scanned.text)
                            else -> Step.Failed("This is not a bearer note.", "Not a bearer note")
                        }
                        scanned is Scanned.Code -> when {
                            scanned.notes -> Step.Paying(text, scanned.amountMsat, reference = scanned.reference, memo = scanned.memo)
                            else -> Step.Failed("This address names no hub you use, and no onchain address to pay.", "Can't pay this")
                        }
                        scanned is Scanned.Visit -> Step.Visit(text, scanned.amountMsat, scanned.reference, scanned.memo)
                        scanned is Scanned.Bitcoin -> when (val asked = scanned.amount) {
                            null -> Step.Address(scanned.address)
                            else -> quoting(scanned.address, asked)
                        }
                        scanned is Scanned.Payment -> taking(text, false)
                        scanned is Scanned.Bearer -> Step.TakeBearer(scanned)
                        scanned is Scanned.BearerDrop -> Step.BearerDrop(scanned.relays, scanned.text)
                        scanned is Scanned.Invoice -> engine.invoiceQuote(text).fold(
                            { Step.Invoice(text, it) },
                            { Step.Failed(explain(it)) },
                        )
                        scanned is Scanned.Lnurl -> asking(text)
                        else -> Step.Failed("Nothing to pay there.", "Nothing to pay")
                    }
                },
                { Step.Failed(explain(it), "Can't read this") },
            )
        }
    }

    // Why a payment failed: its hub's fees to approve first, if it charges
    // more than agreed, and the payment made `again` then; a fee risen since
    // quoted, to `requote` and confirm at the new price.
    suspend fun unpaid(e: Throwable, requote: (() -> Unit)? = null, again: () -> Unit): Step {
        if (e is LicashException.FeeRose && requote != null) return Step.FeeRose(e.agreedMsat, e.askedMsat, requote)
        val hub = (e as? LicashException.FeesRaised)?.hub
        val raised = hub?.let { engine.feesRaised(it).getOrNull() }
        return if (raised == null) Step.Failed(explain(e)) else Step.Approve(raised, again)
    }

    suspend fun paying(code: String, amount: ULong?, maxFee: ULong, reference: String? = null, memo: String? = null): Step =
        engine.pay(code, amount, maxFee, noteSent(reference, note), shareAs.takeIf { shareCode }).fold(
            { Step.Sent(it.amountMsat, it.handover, code, it.kept) },
            { e ->
                when (e) {
                    is LicashException.Pending -> Step.Later()
                    is LicashException.NoteUnkept ->
                        if (reference == null) Step.NoNote(code, amount, e.hub, maxFee) else Step.Failed(explain(e))
                    else -> unpaid(e, { step = Step.Paying(code, amount, reference = reference, memo = memo) }) {
                        step = Step.Busy(PAYING)
                        scope.launch(stages.begin()) { step = paying(code, amount, maxFee, reference, memo) }
                    }
                }
            },
        )

    fun pay(code: String, amount: ULong?, maxFee: ULong, reference: String? = null, memo: String? = null) {
        step = Step.Busy(PAYING)
        scope.launch(stages.begin()) { step = paying(code, amount, maxFee, reference, memo) }
    }

    // Quoted first: paid at once at a hub trusted holding enough for no
    // more than the fee `shown`, else reviewed, a swap, a hub not added or
    // a fee risen in the way.
    fun plan(s: Step.Paying, amount: ULong?, shown: ULong?) {
        step = Step.Planning
        scope.launch(stages.begin()) {
            step = engine.payQuote(s.code, amount).fold(
                { quote ->
                    if (quote.trusted && quote.swapFrom == null && shown != null && quote.feeMsat <= shown) {
                        step = Step.Busy(PAYING)
                        paying(s.code, amount, shown, quote.reference, quote.memo)
                    } else {
                        Step.Review(s.code, amount, quote)
                    }
                },
                { e -> tooLittle(e) },
            )
        }
    }

    // All the notes at one hub the code names, reviewed with the amount
    // quoted: the payment is held to it, refused if the notes changed.
    fun planAll(s: Step.Paying) {
        step = Step.Planning
        scope.launch(stages.begin()) {
            step = engine.payAllQuote(s.code).fold(
                { quote -> Step.Review(s.code, quote.amountMsat, quote, all = true) },
                { e -> tooLittle(e) },
            )
        }
    }

    fun requoteInvoice(invoice: Step.Invoice) {
        step = Step.Busy("Getting a price")
        scope.launch(stages.begin()) {
            step = engine.invoiceQuote(invoice.text).fold({ invoice.copy(quote = it) }, { Step.Failed(explain(it)) })
        }
    }

    fun payInvoice(invoice: Step.Invoice) {
        step = Step.Busy(PAYING)
        scope.launch(stages.begin()) {
            step = engine.payInvoice(invoice.text, invoice.quote, invoice.address).fold(
                { if (it.state == State.DONE) Step.Paid(it.amountMsat, it.feeMsat) else Step.Later(it) },
                { e -> unpaid(e, { requoteInvoice(invoice) }) { payInvoice(invoice) } },
            )
        }
    }

    fun payOut(quote: PayoutQuote, asked: ULong?) {
        step = Step.Busy("Setting it up with the provider")
        scope.launch(stages.begin()) {
            step = engine.payOut(quote, asked).fold(
                { Step.PayingOut(it.amountMsat, quote.depth, it) },
                { e ->
                    if (e is LicashException.ContractEndsSoon) return@fold Step.ContractEnds(e.hub)
                    when (val failed = unpaid(e, { quote(quote.address, asked) }) { payOut(quote, asked) }) {
                        is Step.Failed -> Step.Failed(payoutFailedSaid(e), failed.title, failed.why, again = { quote(quote.address, asked) })
                        else -> failed
                    }
                },
            )
        }
    }


    LaunchedEffect(link) { link?.let { read(it) } }
    // A sender's phone held against this one, if turned on: the bearer note it shows, read as scanned.
    TapReader(engine.prefs.tapToSend && cashOut == null && step == Step.Looking) { read(it) }
    // Each step after a wait tells how long it took.
    val waiting = step is Step.Busy || step == Step.Planning || step == Step.Quoting
    val wait = rememberWait(waiting, failed = step is Step.Failed)
    SettleActions(stages, waiting, failed = step is Step.Failed, pending = step is Step.Later, owner = step::class)
    Column(Modifier.fillMaxSize().padding(horizontal = 24.dp)) {
        TopBar(
            when {
                bearerOnly -> "Receive"
                cashOut == null && ownAddress == null -> "Send"
                else -> "Cash out"
            },
            back,
        )
        Column(Modifier.fillMaxWidth().weight(1f).verticalScroll(rememberScrollState()).navigationBarsPadding().padding(bottom = 16.dp)) {
            CompositionLocalProvider(LocalWait provides wait, LocalActionProgress provides stages) {
                // Each step fades into the next; one that only changes what it shows does not.
                AnimatedContent(
                    targetState = step,
                    modifier = Modifier.fillMaxWidth(),
                    transitionSpec = { fadeIn(tween(150, delayMillis = 50)) togetherWith fadeOut(tween(50)) },
                    contentKey = { it::class },
                    label = "step",
                ) { s ->
                    // One column, as the step was before it faded: its parts stacked, not laid over each other.
                    Column(Modifier.fillMaxWidth()) {
                        when (s) {
                            Step.Looking -> {
                                if (cashOut == null && !bearerOnly) {
                                    // Money in text, for whoever has it, is a mode of its own: not what most come for.
                                    Segmented(
                                        listOf(ADDRESS_OR_INVOICE, BEARER_NOTE),
                                        if (bearerMode) 1 else 0,
                                        Modifier.fillMaxWidth(),
                                    ) { bearerMode = it == 1 }
                                    Spacer(Modifier.height(16.dp))
                                }
                                if (bearerMode && cashOut == null && !bearerOnly) {
                                    // Straight to an amount; past notes are in Activity.
                                    MakeBearer(
                                        engine,
                                        ui,
                                        moved = { progress?.invoke(it) ?: run { step = Step.Adding(it.amountMsat) } },
                                    ) { makeBearer(it) }
                                } else {
                                    if (cashOut != null) {
                                        Spacer(Modifier.height(8.dp))
                                        BigButton("To this wallet", Modifier.fillMaxWidth().testTag("to-own")) {
                                            scope.launch {
                                                engine.bitcoinAddress().fold(
                                                    { own = it; step = Step.Address(it) },
                                                    { step = Step.Failed(explain(it)) },
                                                )
                                            }
                                        }
                                        Spacer(Modifier.height(16.dp))
                                    }
                                    // What Paste takes, typed: a Licash or Bitcoin address, a Lightning invoice or address.
                                    if (!bearerOnly) {
                                        OutlinedTextField(
                                            value = typed,
                                            onValueChange = { typed = it },
                                            modifier = Modifier.fillMaxWidth().testTag("pay-to"),
                                            singleLine = true,
                                            label = { Text(if (cashOut != null) "Onchain address" else ADDRESS_OR_INVOICE) },
                                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Go),
                                            keyboardActions = KeyboardActions(onGo = { if (typed.isNotBlank()) read(typed.trim()) }),
                                            shape = RoundedCornerShape(14.dp),
                                        )
                                        Spacer(Modifier.height(12.dp))
                                        BigButton("Continue", Modifier.fillMaxWidth().testTag("continue"), enabled = typed.isNotBlank()) {
                                            read(typed.trim())
                                        }
                                        Spacer(Modifier.height(8.dp))
                                    }
                                    BigButton(
                                        if (scanning) "Stop scanning" else "Scan a QR code",
                                        Modifier.fillMaxWidth().testTag("scan"),
                                        quiet = true,
                                    ) {
                                        cameraDenied = false
                                        scanning = !scanning
                                    }
                                    if (cameraDenied) {
                                        Spacer(Modifier.height(8.dp))
                                        Text(
                                            CAMERA_DENIED,
                                            modifier = Modifier.fillMaxWidth().testTag("camera-denied"),
                                            style = MaterialTheme.typography.bodySmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            textAlign = TextAlign.Center,
                                        )
                                    }
                                    if (scanning) {
                                        Spacer(Modifier.height(12.dp))
                                        Scanner(
                                            Modifier.fillMaxWidth().aspectRatio(1f).clip(RoundedCornerShape(24.dp)),
                                            animated = cashOut == null,
                                            denied = { scanning = false; cameraDenied = true },
                                        ) {
                                            scanning = false
                                            read(it)
                                        }
                                    }
                                    Spacer(Modifier.height(8.dp))
                                    BigButton("Paste", Modifier.fillMaxWidth().testTag("paste"), quiet = true) {
                                        scope.launch {
                                            val clip = clipboard.getClipEntry()?.clipData
                                            val text = clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString()?.trim()
                                            empty = text.isNullOrEmpty()
                                            if (!text.isNullOrEmpty()) read(text)
                                        }
                                    }
                                    if (empty) {
                                        Spacer(Modifier.height(8.dp))
                                        Text(
                                            "Nothing copied yet",
                                            modifier = Modifier.fillMaxWidth(),
                                            style = MaterialTheme.typography.bodySmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            textAlign = TextAlign.Center,
                                        )
                                    }
                                    // Or someone paid before, by name.
                                    if (cashOut == null && !bearerOnly) Contacts(engine, ui) { read(it.code) }
                                }
                            }
                            is Step.Paying -> Paying(
                                engine,
                                ui,
                                s,
                                {
                                    NoteFields(note, { note = it }, shareCode, { shareCode = it }, codes, shareAs, { shareAs = it }, s.reference)
                                },
                                { planAll(s) },
                                receiptAllowed(s.visit, s.reference, cashOut != null, bearerOnly),
                                { signed = it },
                            ) { amount, shown -> plan(s, amount, shown) }
                            is Step.Receipt -> ReceiptReview(engine, s.text, back)
                            is Step.Busy -> Middle("${s.doing}…")
                            Step.Planning -> Middle("Getting the price…")
                            is Step.Review -> Review(
                                s.quote,
                                payee(engine, s.code),
                                s.through.takeIf { ui.developer },
                                if (s.all) allScope(s.quote, known(engine, ui.balance, s), ui.hubs.size > 1) else null,
                                { pay(s.code, s.amount, s.quote.feeMsat, s.quote.reference, s.quote.memo) },
                            ) {
                                // A swap first: any provider that could, to choose.
                                if (ui.developer && s.quote.swapFrom != null) {
                                    Providers {
                                        engine.payOffers(s.code, s.amount).map { offers ->
                                            val swaps = offers.filter { it.provider != null }
                                            val current = s.provider ?: swaps.firstOrNull()?.provider
                                            swaps.map { o ->
                                                val provider = o.provider!!
                                                val name = o.providerName ?: host(provider)
                                                Offer(
                                                    name,
                                                    msatFeeOf(o.quote.feeMsat, o.quote.amountMsat),
                                                    null,
                                                    provider == current,
                                                ) {
                                                    step = Step.Planning
                                                    scope.launch(stages.begin()) {
                                                        step = engine.choosePayOffer(s.code, s.amount, provider).fold(
                                                            { Step.Review(s.code, s.amount, it, provider, name, s.all) },
                                                            { Step.Failed(explain(it)) },
                                                        )
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            is Step.Visit -> Ask(
                                "Pay at their hub?",
                                "Their hub is not one of yours.",
                                "Pay there",
                                {
                                    val paying = Step.Paying(s.code, s.asked, visit = true, reference = s.reference, memo = s.memo)
                                    if (s.asked != null) plan(paying, null, null) else step = paying
                                },
                                back,
                            )
                            Step.Quoting -> Middle("Getting a price…")
                            is Step.Invoice -> Invoice(s.quote, s.address, { payInvoice(s) }) {
                                if (ui.developer) {
                                    Providers {
                                        engine.invoiceOffers(s.text).map { offers ->
                                            offers.map { o ->
                                                val through = o.provider.name ?: host(o.provider.url)
                                                Offer(
                                                    through,
                                                    msatFeeOf(o.feeMsat, o.amountMsat),
                                                    "from ${name(o.hub)}",
                                                    o == s.quote,
                                                ) { step = s.copy(quote = o) }
                                            }
                                        }
                                    }
                                }
                            }
                            is Step.Lnurl -> ToLnurl(s.pay) { amount -> scope.launch(stages.begin()) { step = invoicing(s.pay, amount) } }
                            is Step.Address -> ToAddress(
                                s.address,
                                own = s.address == own,
                                range = addressRange,
                                prefill = cashOutAmount.takeIf { cashOut != null },
                                all = if (cashOut != null) "Cash out all" else "Send all",
                            ) { amount -> quote(s.address, amount) }
                            is Step.Payout -> Payout(s.quote, s.quote.address == own, ui.hubs.size > 1, { payOut(s.quote, s.asked) }) {
                                if (ui.developer) {
                                    Providers {
                                        engine.payoutOffers(s.quote.address, s.asked, s.quote.hub).map { offers ->
                                            offers.map { o ->
                                                Offer(
                                                    o.providerName ?: host(o.provider),
                                                    msatFeeOf(o.feeMsat, satToMsat(o.amount)),
                                                    null,
                                                    o.provider == s.quote.provider,
                                                ) { step = Step.Payout(o, s.asked) }
                                            }
                                        }
                                    }
                                }
                            }
                            is Step.PayingOut -> Told(
                                "Sending ${msat(s.amount)}",
                                "Arrives in ${arrives(s.depth, LocalBlockSeconds.current)}",
                                back,
                                progress = s.activity?.let { a -> progress?.let { { it(a) } } },
                            )
                            is Step.Paid -> Done("Paid ${msat(s.amount)}", back, if (s.fee > 0uL) "Fee ${msatFeeOf(s.fee, s.amount)}" else null)
                            is Step.Sent -> Sent(engine, s, back)
                            // Not to pay again: it finishes by itself.
                            is Step.Later -> Told(
                                "Under way",
                                FINISHES_BY_ITSELF,
                                back,
                                progress = underWay(s.activity, ui.history)?.let { a -> progress?.let { { it(a) } } },
                            )
                            is Step.Received -> Done(
                                "${s.title} ${msat(s.amount)}",
                                back,
                                if (s.fee > 0uL) "Fee ${msatFeeOf(s.fee, s.amount)}" else null,
                            )
                            is Step.BearerMade -> BearerNote(
                                s.item.text.orEmpty(),
                                s.item.amountMsat,
                                drop = { engine.bearerDrop(s.item.id) },
                            ) {
                                PresentedNote(engine, s.item)
                                BigButton("Done", Modifier.fillMaxWidth().testTag("done"), onClick = back)
                            }
                            is Step.TakeBearer -> TakeBearer(s.note, { takeBearer(s.note) }, back)
                            is Step.BearerDrop -> Outcome(
                                Tone.ASK,
                                "Fetch the note?",
                                "${bearerDropRelays(s.relays).joinToString(", ")}\n\n$BEARER_DROP_FETCH_TELLS",
                                titleTag = "send-bearer-drop",
                                detailTag = "ask",
                            ) {
                                BigButton("Fetch note", Modifier.fillMaxWidth().testTag("bearer-drop-fetch")) { fetchBearer(s) }
                                Spacer(Modifier.height(12.dp))
                                BigButton("Cancel", Modifier.fillMaxWidth().testTag("cancel"), quiet = true, onClick = back)
                            }
                            Step.AlreadyHeld -> Done("Already received", back, ALREADY_RECEIVED)
                            is Step.NoNote -> Ask(
                                "Send without the note?",
                                "${name(s.hub)} can't carry a note with a payment. They would get the payment, but not your note" +
                                    (if (shareCode) " or your address." else "."),
                                "Send without the note",
                                {
                                    note = ""
                                    shareCode = false
                                    pay(s.code, s.amount, s.maxFee)
                                },
                                back,
                            )
                            is Step.Trust -> Ask(
                                "Take it?",
                                "It is at ${name(s.hub)}, a hub you don't use yet. Taking it adds that hub.",
                                "Take it",
                                { take(s.payment, true) },
                                back,
                            )
                            is Step.Approve -> Ask(
                                "Approve higher fees?",
                                "${name(s.raised.hub)} raised its fees since your contract there opened.\n\n" +
                                    raises(s.raised).joinToString("\n") { "${it.what}: ${it.now}, was ${it.agreed}" },
                                "Approve and pay",
                                {
                                    step = Step.Busy("Approving the new fee")
                                    scope.launch(stages.begin()) {
                                        engine.approveFees(s.raised).fold({ s.again() }, { step = Step.Failed(explain(it)) })
                                    }
                                },
                                back,
                            )
                            is Step.FeeRose -> Ask("The fee went up", feeRose(s.agreed, s.asked), "See new price", s.requote, back)
                            is Step.Failed -> Ask(
                                s.title,
                                if (ui.developer && s.raw != null) "${s.why}\n\n${s.raw}" else s.why,
                                "Try again",
                                s.again ?: { step = Step.Looking },
                                back,
                                failed = true,
                                instead = s.coin?.let { target -> { coinTarget = target } },
                            )
                            is Step.ContractEnds -> Ask(
                                "Can't send yet",
                                contractEndsSoonSaid(s.hub),
                                "Renew",
                                { toHub?.invoke(s.hub) ?: back() },
                                back,
                            )
                            is Step.AddFirst -> {
                                LaunchedEffect(s) { if (ui.offer == null && s.addable) quoted = engine.protectable() }
                                LaunchedEffect(s, ui.balance) { heldCoins = engine.sendableCoins().getOrDefault(emptyList()) }
                                // Protected first where a hub takes a coin, as on the page for what is onchain.
                                val protectable = offer != null && fitting(offer).isNotEmpty()
                                Outcome(
                                    Tone.ASK,
                                    notEnough(ui.balance.notesMsat),
                                    "${s.why}\n\n" + addFirst(s.addable, protectable),
                                    detailTag = "ask",
                                ) {
                                    // On its way only: nothing to do but wait.
                                    if (protectable) {
                                        BigButton("Open a contract with it", Modifier.fillMaxWidth().testTag("protect-it")) {
                                            protecting = true
                                        }
                                        Spacer(Modifier.height(12.dp))
                                    }
                                    val add = @Composable {
                                        BigButton(
                                            "Open a contract",
                                            Modifier.fillMaxWidth().testTag("add-to-balance"),
                                            enabled = heldCoins.isNotEmpty(),
                                        ) { movingCoin = true }
                                        Spacer(Modifier.height(12.dp))
                                    }
                                    // The contract offered is the way in; with none offered, the coin sheet says what can be done.
                                    if (s.addable && !protectable) add()
                                    // An address being paid: a coin held onchain can go there whole, with no hub.
                                    s.coin?.let { target ->
                                        BigButton(SEE_COINS, Modifier.fillMaxWidth().testTag("see-coins"), quiet = true) { coinTarget = target }
                                        Spacer(Modifier.height(12.dp))
                                    }
                                    BigButton("Cancel", Modifier.fillMaxWidth().testTag("cancel"), quiet = true, onClick = back)
                                }
                            }
                            is Step.Adding -> Told("Adding ${msat(s.amount)}", ADDING, back)
                            is Step.OutsideRange -> Outcome(
                                Tone.ASK,
                                "Can't send that amount onchain",
                                payoutRangeSaid(s.range, s.asked),
                                detailTag = "outside-range",
                            ) {
                                s.nearest?.let { nearest ->
                                    BigButton("Use ${sat(nearest)}", Modifier.fillMaxWidth().testTag("use-nearest")) {
                                        quote(s.address, nearest)
                                    }
                                    Spacer(Modifier.height(12.dp))
                                }
                                s.coin?.let { target ->
                                    BigButton(SEE_COINS, Modifier.fillMaxWidth().testTag("see-coins"), quiet = true) { coinTarget = target }
                                    Spacer(Modifier.height(12.dp))
                                }
                                BigButton("Cancel", Modifier.fillMaxWidth().testTag("cancel"), quiet = true, onClick = back)
                            }
                            is Step.CoinsInstead -> Ask(
                                COINS_INSTEAD_TITLE,
                                COINS_INSTEAD_SAYS,
                                COINS_INSTEAD_ACTION,
                                { coinTarget = s.coin },
                                back,
                            )
                            is Step.NothingYet -> Ask(
                                "Nothing to pay with yet",
                                "${s.why}\n\n$RECEIVE_FIRST",
                                "Receive",
                                toReceive ?: back,
                                back,
                            )
                        }
                    }
                }
            }
        }
    }
}

/** The title of the page of a payment that finds too little in the balance. */
internal fun notEnough(notes: ULong): String = if (notes > 0uL) "Not enough in your balance" else "Your bitcoin isn't in Licash yet"

/**
 * Why bitcoin held is not paid with yet, and what can be done: added now
 * if `addable`, else only waited for; protected first if `offered`.
 */
internal fun addFirst(addable: Boolean, offered: Boolean): String = when {
    !addable -> "You pay from your balance, and your bitcoin is still on its way to it. Try again once it has arrived."
    offered -> "You pay from your balance. Open a contract with your bitcoin: it joins your balance, covered by a " +
        "contract at your hub, for a fee."
    else -> "You pay from your balance. Open a contract with a coin of yours to use it here."
}

/** A coin being added to the balance, before it can be paid with. */
/** The first mode of Send's first step: an address or invoice, scanned, pasted, typed or picked from the contacts. */
internal const val ADDRESS_OR_INVOICE = "Address or invoice"

/** The other mode of Send's first step: a bearer note made. */
internal const val BEARER_NOTE = "Bearer note"

/** A coin being added to the balance, before it can be paid with. */
/** What a payment handed over to finish by itself asks of the owner: nothing. */
internal const val FINISHES_BY_ITSELF = "It finishes by itself, even with the app closed. You're told once it's done."

internal const val ADDING = "It joins your balance once confirmed onchain, in about an hour. Pay then."

/** What to do when nothing is held at all. */
internal const val RECEIVE_FIRST = "You pay from your balance, and it is empty. Receive some first."

/** One fact of a payment to confirm: `tag` names its value, for the tests; a fee's `share` of the amount. */
private class Fact(val label: String, val value: String, val tag: String, val share: String? = null, val fee: FeeBreakdown? = null)

/** What a payment costs and when it arrives, to confirm it by, in msat: with what it comes to, if it costs. */
private fun costs(
    amount: ULong,
    fee: ULong,
    arrives: String,
    breakdown: FeeBreakdown = FeeBreakdown(amount, fee),
): List<Fact> = listOfNotNull(
    Fact("Fee", if (fee == 0uL) "None" else compared(fee), "fee", share(fee, amount), breakdown),
    if (fee > 0uL) Fact("Total", compared(amount + fee), "total") else null,
    Fact("Arrives", arrives, "arrives"),
)

/** How long a payment on Bitcoin takes to count, `depth` blocks deep, of `blockSecs` each. */
internal fun arrives(depth: UInt, blockSecs: UInt = BITCOIN_BLOCK_SECONDS): String =
    "about ${minutes(depth.toLong() + 1, blockSecs)} min"

/**
 * A payment to confirm: how much, then what there is to know before
 * agreeing, a fact a line, and one button. `head` goes under the amount,
 * `more` under the button.
 */
@Composable
private fun Confirm(
    amount: ULong,
    facts: List<Fact>,
    action: String,
    act: () -> Unit,
    head: @Composable () -> Unit = {},
    more: @Composable () -> Unit = {},
    enabled: Boolean = true,
) {
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        Spacer(Modifier.height(32.dp))
        Text(figureFraction(compared(amount)), modifier = Modifier.testTag("paying"), style = Heading)
        head()
        Facts(facts)
        Waited(modifier = Modifier.fillMaxWidth().padding(top = 8.dp))
        Spacer(Modifier.height(24.dp))
        BigButton(action, Modifier.fillMaxWidth().testTag("confirm"), enabled = enabled, onClick = act)
        more()
    }
}

@Composable
private fun Facts(facts: List<Fact>) {
    Group("") {
        facts.forEachIndexed { i, fact ->
            if (i > 0) Divider()
            val fee = fact.fee
            if (fee != null) FeeLine(fact.label, fee.fee, fee.amount, fact.tag, fact.value, fee)
            else Line(fact.label, fact.value, tag = fact.tag, share = fact.share)
        }
    }
}

/**
 * Whether paying a code in notes offers "Send all": one that names no
 * amount, at a hub of the wallet's. Not one it asks an amount of, nor a hub
 * only visited, whose notes are not the wallet's.
 */
internal fun offersAll(asked: ULong?, visit: Boolean): Boolean = asked == null && !visit

/**
 * A code to pay in notes: the amount it asks, or one typed straight in.
 * The keyboard's action only hides it: the button pays. At a hub not
 * added, what it costs is told next, once known.
 */
@Composable
private fun Paying(
    engine: Engine,
    ui: Ui,
    s: Step.Paying,
    noting: @Composable () -> Unit,
    all: () -> Unit,
    receiptAllowed: Boolean,
    signedPay: (SignedPayment) -> Unit,
    pay: (amount: ULong?, shown: ULong?) -> Unit,
) {
    var amount by remember { mutableStateOf(s.asked?.toLong()) }
    // What the wallet pays as things stand, at a hub trusted holding
    // enough: none known, a swap or a visit in the way, told next.
    var exact by remember { mutableStateOf<ULong?>(null) }
    LaunchedEffect(amount, ui.balance) {
        exact = null
        val a = amount?.takeIf { !s.visit && it > 0 } ?: return@LaunchedEffect
        delay(250)
        exact = engine.payFee(s.code, if (s.asked == null) a.toULong() else null).getOrNull()
    }
    // A receipt, asked for by the payer: only where the hub that would actually pay (as quoted: its own notes, no
    // swap) holds payments for a signature. Asked again as the amount changes, and forgotten with the code.
    var requireReceipt by remember(s.code) { mutableStateOf(false) }
    var signedWords by remember(s.code) { mutableStateOf("") }
    var receiptAt by remember(s.code) { mutableStateOf<ReceiptHub?>(null) }
    var receiptWhy by remember(s.code) { mutableStateOf(CHECKING_RECEIPT) }
    LaunchedEffect(s.code, amount, ui.balance, receiptAllowed) {
        receiptAt = null
        if (!receiptAllowed) {
            receiptWhy = notOfferedWords(s.reference, null)
            return@LaunchedEffect
        }
        val a = amount?.takeIf { it > 0 }
        if (a == null) {
            receiptWhy = ENTER_AMOUNT
            return@LaunchedEffect
        }
        receiptWhy = CHECKING_RECEIPT
        delay(250)
        val quote = engine.payQuote(s.code, if (s.asked == null) a.toULong() else null).getOrNull()
        val hubs = engine.receiptAction(ReceiptRequest.hubs(), changes = false).mapCatching(ReceiptAnswer::hubs)
            .onSuccess { found -> engine.sees(found.mapNotNull { it.height }.maxOrNull()) }.getOrNull()
        receiptAt = if (quote != null && hubs != null) receiptHub(quote, hubs) else null
        receiptWhy = notOfferedWords(s.reference, quote)
    }
    // Asked for, it is never put aside for an ordinary payment: not offered, it is off and says why.
    val receiptStands = receiptAt
    val signing = receiptStands.takeIf { requireReceipt }
    val receipt = signing != null
    // Else the most a hub would charge: the code may name several.
    val estimatedHub = amount?.takeIf { !s.visit }
        ?.let { ui.hubs.maxByOrNull { hub -> payingUpTo(hub) } }
    val fee = exact ?: estimatedHub?.let { payingUpTo(it) }
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        Spacer(Modifier.height(32.dp))
        if (s.asked == null) {
            AmountField(amount, { amount = it })
        } else {
            Text(figureFraction(msat(s.asked)), modifier = Modifier.testTag("paying"), style = Heading)
        }
        if (s.visit) {
            s.memo?.let { Facts(listOf(Fact("For", it, "memo"))) }
        } else if (receipt) {
            // Fee and total come with the preview, in the review that follows.
            Facts(listOf(Fact("To", payee(engine, s.code), "to")))
        } else {
            Facts(
                listOfNotNull(
                    Fact("To", payee(engine, s.code), "to"),
                    s.memo?.let { Fact("For", it, "memo") },
                    Fact(
                        "Fee",
                        fee?.let { if (it == 0uL) "None" else if (exact != null) msat(it) else "Up to ${msat(it)}" } ?: "",
                        "fee",
                        fee?.let { f -> amount?.let { share(f, it.toULong()) } },
                        fee?.let { f -> amount?.let { a -> estimatedHub?.let { hub -> FeeBreakdown(
                            a.toULong(), f,
                            components = listOf((if (exact != null) "Hub" else "Hub (estimate)") to f),
                            rate = org.licash.core.Rate(hub.feeBaseMsat, 0uL),
                            noteMsat = hub.feeOutputMsat,
                            explanation = if (exact != null) {
                                "What paying costs now, the notes it spends and makes counted."
                            } else {
                                "Upper estimate using current terms at ${name(hub.url)}, with its fee for each note made. The hub used to pay may charge less."
                            },
                        ) } } },
                    ),
                    Fact("Arrives", "Instantly", "arrives"),
                ),
            )
        }
        Spacer(Modifier.height(16.dp))
        if (isLicashCode(s.code) && !s.visit) {
            RequireReceipt(
                receipt,
                { requireReceipt = it },
                receiptWhy.takeIf { receiptStands == null },
                signedWords,
                { signedWords = it },
            )
            if (receipt) signedWhy(signedWords)?.takeIf { signedWords.isNotEmpty() }?.let { Problem(it, error = false, modifier = Modifier.testTag("receipt-why")) }
        }
        if (!receipt) noting()
        Spacer(Modifier.height(24.dp))
        BigButton(
            if (s.visit) "Continue" else if (receipt) "Review" else "Pay",
            Modifier.fillMaxWidth().testTag("confirm"),
            enabled = amount != null && (!receipt || signedWhy(signedWords) == null),
        ) {
            val asked = amount?.toULong()
            if (signing == null) {
                pay(if (s.asked == null) asked else null, exact)
            } else if (asked != null && signedWhy(signedWords) == null) {
                signedPay(SignedPayment(signing.url, s.code, asked, signedWords.trim()))
            }
        }
        // A code that names no amount, at a hub of yours: all the notes there.
        if (offersAll(s.asked, s.visit) && !receipt) {
            Spacer(Modifier.height(12.dp))
            BigButton("Send all", Modifier.fillMaxWidth().testTag("all"), quiet = true) { all() }
        }
    }
}

/**
 * A payment in notes to review: what it pays and costs, the swap bringing
 * notes to its hub first, and whether that hub is one not added.
 */
@Composable
private fun Review(quote: PayQuote, to: String, through: String?, all: AllScope?, pay: () -> Unit, more: @Composable () -> Unit) {
    val swap = quote.swapFrom
    Confirm(
        quote.amountMsat,
        listOfNotNull(
            Fact("To", to, "to"),
            quote.memo?.let { Fact("For", it, "memo") },
            quote.reference?.let { Fact("Reference", it, "reference") },
        ) +
            costs(quote.amountMsat, quote.feeMsat, if (swap == null) "Instantly" else "Shortly") + listOfNotNull(
            swap?.let { Fact("Moved first", "${msat(quote.swappedMsat)} from ${name(it)}", "moves") },
            through?.let { Fact("Through", it, "through") },
            all?.let { Fact("From", name(quote.hub), "from") },
            all?.left?.let { Fact("Left there", if (it == 0uL) "None" else msat(it), "left") },
        ),
        "Pay",
        pay,
        head = {
            if (all != null && all.others) {
                Text(
                    ALL_AT_ONE_HUB,
                    modifier = Modifier.padding(top = 8.dp).testTag("all-scope"),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
            }
            if (!quote.trusted) {
                Text(
                    "At ${name(quote.hub)}, a hub you have not added",
                    modifier = Modifier.padding(top = 8.dp).testTag("not-added"),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
            }
            // A swap first above what one usually costs: said, hers to pay or not.
            swap?.let { highFee(quote.swapFeeMsat, quote.swappedMsat, usualFeeMsat(quote.swappedMsat)) }?.let {
                Text(
                    it,
                    modifier = Modifier.padding(top = 8.dp).testTag("high-fee"),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.error,
                    textAlign = TextAlign.Center,
                )
            }
        },
        more = more,
    )
}

/** Said of a "Send all" with several hubs: it takes the notes at one only. */
internal const val ALL_AT_ONE_HUB = "Send all sends only what you hold at this hub. What you hold at your other hubs stays where it is."

/** What a "Send all" review adds: what stays at its hub once paid, if known, and whether other hubs hold notes too. */
internal class AllScope(val left: ULong?, val others: Boolean)

/**
 * What the wallet is left holding at the hub of `quote` after paying it, from
 * `holdings` read with the balance now: none known (null) with no reading, a hub
 * missing from it, or a swap bringing notes first, which makes the rest unknown.
 */
internal fun allScope(quote: PayQuote, holdings: List<Holding>?, others: Boolean): AllScope {
    val held = holdings?.find { sameHub(it.hub, quote.hub) }?.availableMsat
    val left = held?.takeIf { quote.swapFrom == null }?.let { (it - minOf(it, quote.amountMsat + quote.feeMsat)) }
    return AllScope(left, others)
}

@Composable
private fun known(engine: Engine, balance: Balance, key: Any): List<Holding>? {
    var read by remember(key, balance) { mutableStateOf<List<Holding>?>(null) }
    LaunchedEffect(key, balance) { read = engine.holdings().getOrNull() }
    return read
}

/** A provider's offer, in a list to choose from, by what it `cost`s (its fee and share): `choose` takes it. */
private class Offer(val name: String, val cost: String, val detail: String?, val current: Boolean, val choose: () -> Unit)

/**
 * Every provider's offer, once asked, `load`ing them: to choose another
 * than the one picked, in advanced mode.
 */
@Composable
private fun Providers(load: suspend () -> Result<List<Offer>>) {
    val scope = rememberCoroutineScope()
    var offers by remember { mutableStateOf<List<Offer>?>(null) }
    var asking by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val wait = rememberWait(asking, failed = error != null)
    Spacer(Modifier.height(16.dp))
    val list = offers
    if (list == null) {
        TextButton(
            enabled = !asking,
            onClick = {
                asking = true
                error = null
                scope.launch {
                    load().fold({ offers = it }, { error = explain(it) })
                    asking = false
                }
            },
            modifier = Modifier.testTag("providers"),
        ) { Text(if (asking) "Asking the providers…" else "All providers") }
        Waited(wait, Modifier.padding(start = 12.dp))
    } else {
        Text(
            if (list.size == 1) "The only provider" else "${list.size} providers",
            modifier = Modifier.fillMaxWidth().padding(top = 8.dp),
            style = MaterialTheme.typography.titleSmall,
        )
        Waited(wait)
        list.forEach { o ->
            Row(Modifier.fillMaxWidth().padding(vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(o.cost, style = Amounts, modifier = Modifier.testTag("offer-cost"))
                    Text(
                        listOfNotNull(o.name, o.detail).joinToString(", "),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (o.current) {
                    Text("Chosen", style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary)
                } else {
                    TextButton(onClick = o.choose, modifier = Modifier.testTag("use ${o.name}")) { Text("Use") }
                }
            }
        }
    }
    error?.let {
        Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
    }
}

/**
 * A Lightning invoice to pay: what it asks, and all it costs on top; from
 * which hub, through which swap provider, and how long its sats wait should
 * it not pay. `more` under the button.
 */
@Composable
private fun Invoice(quote: InvoiceQuote, address: String?, pay: () -> Unit, more: @Composable () -> Unit) {
    val provider = quote.provider
    Confirm(
        quote.amountMsat,
        costs(quote.amountMsat, quote.feeMsat, "In seconds", invoiceFee(quote)) + listOfNotNull(
            address?.let { Fact("To", it, "to") },
            Fact("From", name(quote.hub), "from"),
            Fact("Through", provider.name ?: host(provider.url), "through"),
        ),
        "Pay",
        pay,
        more = {
            provider.let {
                Text(
                    refundWait(it.refundBlocks, LocalBlockSeconds.current),
                    modifier = Modifier.fillMaxWidth().padding(top = 12.dp).testTag("refund-wait"),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
            }
            more()
        },
        head = {
            quote.description?.let {
                Text(
                    it,
                    modifier = Modifier.padding(top = 8.dp),
                    style = MaterialTheme.typography.bodyLarge,
                    textAlign = TextAlign.Center,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            // Above what a swap usually costs: said, hers to pay or not.
            highFee(provider.feeMsat, quote.amountMsat, usualFeeMsat(quote.amountMsat))?.let {
                Text(
                    it,
                    modifier = Modifier.padding(top = 8.dp).testTag("high-fee"),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.error,
                    textAlign = TextAlign.Center,
                )
            }
        },
    )
}

/**
 * A Bitcoin address to pay: how much, in whole sat, typed straight in, or
 * all. The keyboard's action continues to what it costs, to confirm.
 */
@Composable
private fun ToAddress(address: String, own: Boolean, range: PayoutRange?, prefill: ULong?, all: String, quote: (ULong?) -> Unit) {
    var amount by remember { mutableStateOf(prefill?.toLong()) }
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        Spacer(Modifier.height(32.dp))
        AmountField(amount, { amount = it }, action = ImeAction.Go, wholeSat = true) { amount?.let { quote(it.toULong()) } }
        Text(
            if (own) "To this wallet" else "To ${shortAddress(address)}",
            modifier = Modifier.testTag("to"),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        range?.let {
            Text(
                payoutLeastSaid(it),
                modifier = Modifier.padding(top = 4.dp).testTag("least"),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Spacer(Modifier.height(32.dp))
        BigButton("Continue", Modifier.fillMaxWidth().testTag("continue"), enabled = amount != null) {
            amount?.let { quote(it.toULong()) }
        }
        Spacer(Modifier.height(12.dp))
        BigButton(all, Modifier.fillMaxWidth().testTag("all"), quiet = true) { quote(null) }
    }
}

/**
 * A Lightning Address or LNURL to pay: how much, within what its service
 * takes, said under it with what it says is paid for.
 */
@Composable
private fun ToLnurl(pay: LnurlPay, invoice: (ULong) -> Unit) {
    var amount by remember { mutableStateOf<Long?>(null) }
    val ok = takes(pay, amount)
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        Spacer(Modifier.height(32.dp))
        AmountField(amount, { amount = it }, action = ImeAction.Go) { if (ok) amount?.let { invoice(it.toULong()) } }
        Text(
            "To ${pay.payee}",
            modifier = Modifier.testTag("to"),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        pay.description?.let {
            Text(
                it,
                modifier = Modifier.padding(top = 4.dp).testTag("for"),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
                maxLines = 3,
            )
        }
        Text(
            takesWords(pay),
            modifier = Modifier.padding(top = 4.dp).testTag("takes"),
            style = MaterialTheme.typography.bodySmall,
            color = if (amount != null && !ok) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Spacer(Modifier.height(32.dp))
        BigButton("Continue", Modifier.fillMaxWidth().testTag("continue"), enabled = ok) {
            amount?.let { invoice(it.toULong()) }
        }
    }
}

/** Whether the service of `pay` takes `amount` msat. */
internal fun takes(pay: LnurlPay, amount: Long?): Boolean =
    amount != null && amount > 0 && amount.toULong() in pay.minMsat..pay.maxMsat

/** What the service of `pay` takes, in words. */
internal fun takesWords(pay: LnurlPay): String = "From ${msat(pay.minMsat)} to ${msat(pay.maxMsat)}"

/**
 * A payout on Bitcoin to confirm: what the address gets, all it costs on
 * top and when it arrives; from which hub, with `several`.
 */
@Composable
private fun Payout(quote: PayoutQuote, own: Boolean, several: Boolean, pay: () -> Unit, more: @Composable () -> Unit) {
    // Paid out in whole sat on Bitcoin, its fees in msat of notes.
    val amount = satToMsat(quote.amount)
    Confirm(
        amount,
        listOf(Fact("To", if (own) "This wallet" else shortAddress(quote.address), "to")) +
            costs(
                amount,
                quote.feeMsat,
                arrives(quote.depth, LocalBlockSeconds.current).replaceFirstChar { it.uppercase() },
                payoutFee(amount, quote.feeMsat, quote.lockFeeMsat, quote.providerFeeMsat, satToMsat(quote.claimFee), quoted = true),
            ) +
            listOfNotNull(
                if (several) Fact("From", name(quote.hub), "from") else null,
                spikeLeast(quote)?.let { Fact("If fees spike", it, "spike-least") },
            ),
        "Send",
        pay,
        more = more,
    )
}

/** What the address gets should fees spike before the claim confirms, when less than the quote, else nothing. */
internal fun spikeLeast(quote: PayoutQuote): String? =
    if (quote.leastAmount < quote.amount) "At least ${sat(quote.leastAmount)} arrives" else null

/** A long address, its ends shown. */
internal fun shortAddress(address: String): String =
    if (address.length <= 20) address else address.take(10) + "…" + address.takeLast(8)

/**
 * The wallet the code `code` pays, to check before paying: its contact's
 * name if one, else the code shortened. A contact's is never shown of
 * another wallet's code.
 */
@Composable
private fun payee(engine: Engine, code: String): String {
    var name by remember(code) { mutableStateOf<String?>(null) }
    LaunchedEffect(code) { name = engine.contactOf(code).getOrNull()?.name }
    return name ?: shortCode(code)
}

/**
 * How a Licash code starts in every wallet of a network, after its prefix
 * (`licash1`, `tlicash1`): the version (`q`), the network's byte, and the
 * first byte of the address, a compressed key's 2 or 3, bar its last bit.
 * Four characters of 5 bits, the same in all, so not shown.
 */
private const val SAME_CHARS = 4

/** How many characters of the wallet's own address a shortened code shows, and of its checksum's end. */
private const val OWN_CHARS = 6
private const val END_CHARS = 6

private val LICASH_PREFIX = Regex("^t?licash1")

/**
 * A payment code shortened to what tells wallets apart: its text without
 * scheme or amount, as a QR code's in upper case too. A Licash code shows
 * its prefix, the first characters of the wallet's address (past those all
 * share) and the end of its checksum; any other, a Bitcoin address, its two ends.
 */
internal fun shortCode(code: String): String {
    val text = code.trim().substringAfter(':').substringBefore('?').lowercase()
    val prefix = LICASH_PREFIX.find(text)?.value
    if (prefix == null || text.length <= prefix.length + SAME_CHARS + OWN_CHARS + END_CHARS) return shortAddress(text)
    val data = text.substring(prefix.length)
    return prefix + "…" + data.substring(SAME_CHARS, SAME_CHARS + OWN_CHARS) + "…" + data.takeLast(END_CHARS)
}

/**
 * Paid; if not to the payee's mailbox, what to hand them. The payee, to keep
 * as a contact, is above Done: a name saved ends it, `back` at once.
 */
@Composable
private fun Sent(engine: Engine, s: Step.Sent, back: () -> Unit) {
    val context = LocalContext.current
    if (s.handover == null) {
        Outcome(Tone.DONE, "Sent ${msat(s.amount)}", titleTag = "result") {
            s.code?.let { SaveContact(engine, it, onSaved = back) }
            Spacer(Modifier.height(12.dp))
            BigButton("Done", Modifier.fillMaxWidth().testTag("done"), onClick = back)
        }
        return
    }
    // Its own layout, not an outcome's: felt the same, once.
    val feel = rememberFeel()
    LaunchedEffect(Unit) { feel.confirm() }
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        Spacer(Modifier.height(32.dp))
        Text("Sent ${msat(s.amount)}", style = MaterialTheme.typography.headlineSmall)
        Text(
            if (s.kept) "They collect it from the hub. If they can't, hand them this" else "Hand them this to finish",
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
        Waited(modifier = Modifier.padding(top = 8.dp), center = true)
        Spacer(Modifier.height(16.dp))
        if (s.handover.length <= 1500) QrCode(s.handover)
        Spacer(Modifier.height(16.dp))
        // A file they open with Licash; as text where no file goes.
        BigButton("Share file", Modifier.fillMaxWidth().testTag("share-file")) {
            context.startActivity(sharePayment(context, s.handover))
        }
        Spacer(Modifier.height(12.dp))
        BigButton("Share as text", Modifier.fillMaxWidth().testTag("share-text"), quiet = true) {
            context.startActivity(sharePaymentText(s.handover))
        }
        s.code?.let { SaveContact(engine, it, onSaved = back) }
        Spacer(Modifier.height(12.dp))
        BigButton("Done", Modifier.fillMaxWidth().testTag("done"), quiet = true, onClick = back)
    }
}

/**
 * What [Outcome] says in its glyph: done, handed over to finish by itself
 * (the app may close), waiting on something quick, a question, or failed.
 */
private enum class Tone { DONE, HANDED, BUSY, ASK, FAILED }

/**
 * Where paying ends, or stops to ask, all alike: a glyph in a disc, a
 * title, a line under it, and its buttons. `titleTag` and `detailTag`
 * name them, for the tests.
 */
@Composable
private fun Outcome(
    tone: Tone,
    title: String,
    detail: String? = null,
    titleTag: String? = null,
    detailTag: String? = null,
    buttons: @Composable ColumnScope.() -> Unit = {},
) {
    val colors = MaterialTheme.colorScheme
    val tint = when (tone) {
        Tone.FAILED -> colors.error
        Tone.ASK -> colors.onSurfaceVariant
        Tone.HANDED -> colors.tertiary
        else -> colors.primary
    }
    // Felt once, as it shows: done or handed over, or failed. A wait or a question is not.
    val feel = rememberFeel()
    LaunchedEffect(tone) {
        when (tone) {
            Tone.DONE, Tone.HANDED -> feel.confirm()
            Tone.FAILED -> feel.reject()
            else -> {}
        }
    }
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        Spacer(Modifier.height(72.dp))
        Box(
            Modifier.size(88.dp).clip(CircleShape).background(tint.copy(alpha = 0.14f)),
            contentAlignment = Alignment.Center,
        ) {
            when (tone) {
                Tone.BUSY -> CircularProgressIndicator(Modifier.size(40.dp), color = tint, strokeWidth = 3.dp)
                // Drawn once as it shows: what the owner was waiting for.
                Tone.DONE -> Cheer(size = 64.dp, sparks = true, color = tint)
                // Not done: handed over to finish, shown as under way, not as a check.
                Tone.HANDED -> Icon(Icons.Default.Refresh, contentDescription = null, Modifier.size(40.dp).testTag("handed"), tint = tint)
                Tone.ASK -> Icon(Icons.Outlined.Info, contentDescription = null, Modifier.size(44.dp), tint = tint)
                Tone.FAILED -> Icon(Icons.Filled.Warning, contentDescription = null, Modifier.size(40.dp), tint = tint)
            }
        }
        Spacer(Modifier.height(24.dp))
        Text(
            title,
            // Said by a screen reader as it shows.
            modifier = (titleTag?.let { Modifier.testTag(it) } ?: Modifier)
                .semantics { liveRegion = LiveRegionMode.Polite },
            style = MaterialTheme.typography.headlineSmall,
            textAlign = TextAlign.Center,
        )
        detail?.let {
            Spacer(Modifier.height(8.dp))
            Text(
                it,
                modifier = detailTag?.let { tag -> Modifier.testTag(tag) } ?: Modifier,
                style = MaterialTheme.typography.bodyLarge,
                color = colors.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
        }
        Waited(modifier = Modifier.padding(top = 8.dp), center = true)
        Spacer(Modifier.height(40.dp))
        buttons()
    }
}

/** What a bearer note of `amount` was quoted: the core's answer, or why it gave none. */
private class MakeQuote(val amount: ULong, val result: Result<BearerQuote>)

/**
 * How much to put in a bearer note, and what it means, before it is made:
 * the fee making it charges, as the core quotes it for the amount asked,
 * and what taking it costs. No quote, no note.
 */
@Composable
private fun MakeBearer(engine: Engine, ui: Ui, moved: (Activity) -> Unit, make: (ULong) -> Unit) {
    var amount by remember { mutableStateOf<Long?>(null) }
    val asked = amount?.takeIf { it > 0 }?.toULong()
    var quoted by remember { mutableStateOf<MakeQuote?>(null) }
    // Again as the amount changes, and as the notes or the hubs' terms do.
    LaunchedEffect(asked, ui.balance, ui.hubs) {
        val a = asked ?: run { quoted = null; return@LaunchedEffect }
        delay(250)
        quoted = MakeQuote(a, engine.quoteBearer(null, a))
    }
    val now = quoted?.takeIf { it.amount == asked }
    val quote = now?.result?.getOrNull()
    val short = now?.result?.exceptionOrNull() is LicashException.Insufficient
    val onchain = bearerHeldOnchain(short, ui.balance.onchain)
    var coins by remember { mutableStateOf<List<SendableCoin>>(emptyList()) }
    var moving by remember { mutableStateOf(false) }
    LaunchedEffect(onchain, ui.balance) { if (onchain) coins = engine.sendableCoins().getOrDefault(emptyList()) }
    if (moving) {
        MoveCoinSheet(engine, ui, coins, dismiss = { moving = false }) {
            moving = false
            moved(it)
        }
    }
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        Spacer(Modifier.height(32.dp))
        AmountField(amount, { amount = it })
        if (asked != null && quote != null) {
            Facts(
                listOf(
                    Fact("Fee", bearerFeeWords(quote.feeMsat), "fee", share(quote.feeMsat, asked), FeeBreakdown(
                        asked, quote.feeMsat,
                        components = listOf("Hub" to quote.feeMsat),
                        explanation = "What making it costs now, the notes it spends and makes counted.",
                    )),
                    Fact("Taking it costs", bearerFeeWords(quote.takeFeeMsat), "bearer-take-fee", share(quote.takeFeeMsat, asked)),
                ),
            )
            if (bearerWorthless(asked, quote.takeFeeMsat)) {
                WarningNotice("Not worth taking", BEARER_UNTAKEABLE, Modifier.padding(top = 12.dp).testTag("bearer-untakeable"))
            }
        }
        if (onchain) {
            Text(
                BEARER_ONCHAIN_TITLE,
                modifier = Modifier.padding(top = 16.dp).testTag("bearer-onchain"),
                style = MaterialTheme.typography.titleMedium,
                textAlign = TextAlign.Center,
            )
            Text(
                BEARER_ONCHAIN_SAYS,
                modifier = Modifier.padding(top = 4.dp, bottom = 12.dp).testTag("bearer-onchain-says"),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
            BigButton(
                MOVE_COIN_TITLE,
                Modifier.fillMaxWidth().testTag("move-to-licash"),
                enabled = coins.isNotEmpty(),
            ) { moving = true }
        } else {
            now?.result?.exceptionOrNull()?.let {
                Text(
                    explain(it),
                    modifier = Modifier.padding(top = 8.dp).testTag("bearer-problem"),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.error,
                    textAlign = TextAlign.Center,
                )
            }
        }
        Text(
            BEARER_WARNING,
            modifier = Modifier.padding(top = 16.dp).testTag("bearer-warning"),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
        Spacer(Modifier.height(24.dp))
        BigButton("Make bearer note", Modifier.fillMaxWidth().testTag("confirm"), enabled = asked != null && quote != null) {
            asked?.let(make)
        }
    }
}

/**
 * What she must know before going on, not a failure (apps/DESIGN.md): a
 * warning glyph in the error color, a short title, a line in the page's
 * own colors. Red text is for what failed.
 */
@Composable
private fun WarningNotice(title: String, text: String, modifier: Modifier = Modifier) {
    val colors = MaterialTheme.colorScheme
    Row(modifier.fillMaxWidth(), verticalAlignment = Alignment.Top) {
        Icon(Icons.Filled.Warning, contentDescription = null, Modifier.size(20.dp), tint = colors.error)
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.titleSmall)
            Text(text, style = MaterialTheme.typography.bodyMedium, color = colors.onSurfaceVariant)
        }
    }
}

/**
 * A bearer note read: its amount as it is, the fee to take it (on the
 * button too) and where; a hub not used yet is said, as it is added by
 * taking. One made here is taken back. One taken already is said, not
 * offered, nor one the fee would take whole.
 */
@Composable
private fun TakeBearer(note: Scanned.Bearer, take: () -> Unit, back: () -> Unit) {
    bearerTaken(note.state)?.let {
        Outcome(Tone.ASK, "Already taken", it, detailTag = "ask") {
            BigButton("Done", Modifier.fillMaxWidth().testTag("done"), onClick = back)
        }
        return
    }
    val worthless = bearerWorthless(note.amountMsat, note.feeMsat)
    Confirm(
        note.amountMsat,
        listOf(
            note.feeMsat?.let { fee ->
                Fact("Fee to take it", if (fee == 0uL) "None" else msat(fee), "fee", share(fee, note.amountMsat))
            } ?: Fact("Fee to take it", "Known once the hub is added", "fee"),
            Fact("At", name(note.hub), "hub"),
        ),
        bearerTake(note.madeHere, note.feeMsat),
        take,
        enabled = !worthless,
        head = {
            val said = when {
                worthless -> "Taking it would cost all of it, so it is not worth taking"
                note.madeHere -> "This is your own bearer note"
                !note.trusted -> "At ${name(note.hub)}, a hub you don't use yet. Taking it adds that hub."
                else -> null
            }
            said?.let {
                Text(
                    it,
                    modifier = Modifier.padding(top = 8.dp).testTag("bearer-says"),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
            }
        },
    )
}

/** What a step of reading and paying is doing, as the wait says it. */
private const val READING = "Reading it"
private const val PAYING = "Paying"

/** Waiting on something quick: what, under a spinner. */
@Composable
private fun Middle(text: String) = Outcome(Tone.BUSY, text)

/** It went through: said in a few words, `sub` under them if any. */
@Composable
private fun Done(text: String, back: () -> Unit, sub: String? = null) = Outcome(Tone.DONE, text, sub, titleTag = "result") {
    BigButton("Done", Modifier.fillMaxWidth().testTag("done"), onClick = back)
}

/**
 * It is under way, nothing more asked of the owner: what, and what to
 * expect of it. Shown as soon as the app may close, the rest finishing by
 * itself.
 */
@Composable
private fun Told(text: String, sub: String, back: () -> Unit, progress: (() -> Unit)? = null) =
    Outcome(Tone.HANDED, text, sub, titleTag = "result") {
        BigButton("Done", Modifier.fillMaxWidth().testTag("done"), onClick = back)
        // Followed where it shows in the history, as later from there.
        progress?.let {
            Spacer(Modifier.height(12.dp))
            BigButton("See progress", Modifier.fillMaxWidth().testTag("see-progress"), quiet = true, onClick = it)
        }
    }

/**
 * What a payment said under way is followed as: its `activity`, as the
 * `history` has it now, else (a swap bringing notes first) the newest
 * swap pending. None if neither shows yet.
 */
internal fun underWay(activity: Activity?, history: List<Activity>): Activity? =
    if (activity != null) {
        history.find { it.id == activity.id && it.kind == activity.kind } ?: activity
    } else {
        history.firstOrNull { it.kind == Kind.SWAP && it.state == State.PENDING }
    }

/**
 * A question, or what went wrong `failed`: its `title`, why under it
 * (tagged `ask`), and what to do about it or leave.
 */
@Composable
private fun Ask(
    title: String,
    why: String,
    action: String,
    act: () -> Unit,
    back: () -> Unit,
    failed: Boolean = false,
    instead: (() -> Unit)? = null,
) = Outcome(if (failed) Tone.FAILED else Tone.ASK, title, why, detailTag = "ask") {
    BigButton(action, Modifier.fillMaxWidth().testTag("confirm"), onClick = act)
    Spacer(Modifier.height(12.dp))
    instead?.let {
        BigButton(SEE_COINS, Modifier.fillMaxWidth().testTag("see-coins"), quiet = true, onClick = it)
        Spacer(Modifier.height(12.dp))
    }
    BigButton("Cancel", Modifier.fillMaxWidth().testTag("cancel"), quiet = true, onClick = back)
}
