package org.licash.wallet.ui

import android.content.ClipData
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Person
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.draw.clip
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.licash.core.Activity
import org.licash.core.Code
import org.licash.core.DonationAddress
import org.licash.core.ExtraCode
import org.licash.core.Kind
import org.licash.core.LightningInvoice
import org.licash.core.Network
import org.licash.core.State
import org.licash.wallet.AppLog
import org.licash.wallet.BACKUP_OPENED
import org.licash.wallet.Engine
import org.licash.wallet.Handed
import org.licash.wallet.NOT_LICASH
import org.licash.wallet.explain
import org.licash.wallet.handedWithin
import org.licash.wallet.msat
import org.licash.wallet.percent
import org.licash.wallet.sat

/** How often an invoice shown is followed, in ms. */
private const val FOLLOW_MS = 3_000L

/** How long copying says it copied, in ms. */
internal const val COPIED_MS = 2_000L

/**
 * What Receive shows: the way asked for, `label` naming it and `says` who
 * pays it.
 */
internal enum class Way(val label: String, val says: String, val tag: String) {
    /** A Lightning invoice a hub makes, or a provider where none does, for an amount: any wallet pays it. */
    LIGHTNING("Lightning invoice", "Any Lightning wallet, for an amount", "way-lightning"),

    /** The wallet's code, called its address, as what one is paid at is: paid in notes. */
    CODE("Licash address", "Licash wallets only", "way-code"),

    /** The code on Bitcoin: an address any wallet pays, handed out once asked for, and the silent payment address. */
    BITCOIN("Onchain address", "Any Bitcoin wallet, onchain", "way-bitcoin"),

    /** The silent payment address alone, for wallets paying those only. */
    SILENT("Silent payment address", "Wallets paying silent payments, onchain", "way-silent"),

    /** A static LNURL of a swap provider's: any wallet pays it, again, while the phone is off. */
    DONATIONS("Donation address", "Any Lightning wallet, again and again, even while you're offline", "way-donations"),

    /** The Lightning Address of an account at a bridge: any wallet pays it, again, into that account. */
    ADDRESS("Lightning Address", "Any Lightning wallet, again and again, into your bridge account", "way-address"),
}

/**
 * Who can pay `way`, and what they pay: said plainly under it, so a payer is
 * never sent to the wrong tab. Nothing about who can see or link a payment.
 * On a `test` network the bitcoin paid is test bitcoin, as the funding guide says.
 */
internal fun senderWords(way: Way, test: Boolean = false): String = when (way) {
    Way.CODE -> "Licash wallets only. Others: use the Lightning or Onchain tab."
    Way.LIGHTNING -> "Any Lightning wallet, once, for this amount."
    Way.BITCOIN -> if (test) "Any wallet or faucet that sends test bitcoin onchain." else "Any Bitcoin wallet or exchange that sends onchain."
    Way.SILENT -> "Silent payment wallets only, onchain."
    Way.DONATIONS -> "Any Lightning wallet, again and again."
    Way.ADDRESS -> "Any Lightning wallet, again and again, into your bridge account."
}

/**
 * What an invoice shown (`request`) asks of the wallet: its payment waits on
 * the wallet's claim, minutes at most, then goes back to its payer.
 */
internal fun invoiceOnlineWords(way: Way, request: String?): String? =
    "Keep Licash open and online until it's paid, or the payment goes back to the payer."
        .takeIf { way == Way.LIGHTNING && request != null }

/** The ways Receive shows a tab of, in its order: the rest are listed under the tab after them. */
internal val TABS = listOf(Way.CODE to "Licash", Way.LIGHTNING to "Lightning", Way.BITCOIN to "Onchain")

/** The first of the Other list: an invoice with a signed receipt, for an amount, in a page of its own. */
internal const val INVOICE_WAY = "Invoice"
internal const val INVOICE_WAY_SAYS = "Ask for an amount, get a signed receipt"

/** The last tab: the other ways to be paid, a bearer note to take, a payment file to open. */
internal const val OTHER_TAB = "Other"

/** Every tab's name, in order. */
internal val TAB_NAMES = TABS.map { it.second } + OTHER_TAB

/**
 * The tab standing out: Other while its list is `listing`, or while `way`,
 * one of its ways, is shown; else the tab of `way`.
 */
internal fun tabIndex(way: Way, listing: Boolean): Int =
    if (listing) TABS.size else TABS.indexOfFirst { it.first == way }.takeIf { it >= 0 } ?: TABS.size

/** The ways of `ways` listed under Other: those with no tab, whichever is shown. */
internal fun otherWays(ways: List<Way>): List<Way> = ways.filter { way -> TABS.none { it.first == way } }

/**
 * The way Receive shows: the one `chosen`, if open (`ways`), else the wallet's
 * code. `chosen` is where it opens, too: Onchain from a hub page asking for
 * an address on Bitcoin.
 */
internal fun shownWay(chosen: Way?, ways: List<Way>): Way =
    chosen?.takeIf { it in ways } ?: Way.CODE

/**
 * What an amount of `amount` msat asks on Bitcoin, in sat: whole sat, rounded
 * up so the payer pays at least what was typed.
 */
internal fun satAsked(amount: Long): Long = amount / 1_000 + if (amount % 1_000 == 0L) 0 else 1

/** The bare address Receive shows on Bitcoin, for `amount` sat if any, as a QR code holds it best. */
internal fun bareQr(address: String, amount: Long?): String =
    "BITCOIN:${address.uppercase()}" + (amount?.let { "?amount=${btc(it.toULong())}" } ?: "")

/**
 * The ways to be paid while a hub trusted takes `lightning` payments, and
 * `silent` ones, and while a provider takes `donations` to the wallet.
 */
internal fun ways(lightning: Boolean, silent: Boolean, donations: Boolean = false, address: Boolean = false): List<Way> =
    listOfNotNull(
        Way.LIGHTNING.takeIf { lightning },
        Way.CODE,
        Way.BITCOIN,
        Way.SILENT.takeIf { silent },
        Way.DONATIONS.takeIf { donations },
        Way.ADDRESS.takeIf { address },
    )

/**
 * Whether the wallet's Licash code can be paid: only with a hub added, the
 * hubs `loaded`. Not while they load, nor with none: no code is asked for,
 * shown, copied or shared then.
 */
internal fun licashCodeOpen(loaded: Boolean, hubs: Int): Boolean = loaded && hubs > 0

/** Said in place of the Licash code while no hub is added: nobody can pay it. */
internal const val NO_HUB = "Add a hub to get a Licash address."

/**
 * Whether the Onchain tab warns that silent payments are found only with a
 * hub: on that tab, the hubs `loaded` and none added. The address itself is
 * found without one.
 */
internal fun silentNeedsHub(way: Way, loaded: Boolean, hubs: Int): Boolean = way == Way.BITCOIN && loaded && hubs == 0

/** Said on the Onchain tab while no hub is added: what is found without one, and what is not. */
internal const val SILENT_NEEDS_HUB = "Silent payments are found once you add a hub. Payments to this address arrive without one."

/** Said in place of the Licash code while the hubs are still loading. */
internal const val LOADING_HUBS = "Loading your hubs…"

/**
 * Whether Lightning is offered, `found` saying whether a provider takes it:
 * while still unknown (null), it is, so that a tap on it asks the amount at
 * once rather than waiting on providers; closed once none is found.
 */
internal fun lightningOpen(found: Boolean?): Boolean = found != false

/**
 * The ways not open to the wallet now, each with why: said grayed out
 * under the others, so none is a mystery. `lookingForDonations` and
 * `lookingForLightning` while providers are still asked.
 */
internal fun closedWays(
    lightning: Boolean,
    silent: Boolean,
    donations: Boolean,
    lookingForDonations: Boolean,
    lookingForLightning: Boolean = false,
): List<Pair<Way, String>> = listOfNotNull(
    when {
        lightning -> null
        lookingForLightning -> Way.LIGHTNING to "Looking for a provider…"
        else -> Way.LIGHTNING to "No provider takes Lightning now"
    },
    (Way.SILENT to "Your hubs don't index silent payments").takeIf { !silent },
    when {
        donations -> null
        lookingForDonations -> Way.DONATIONS to "Looking for a provider…"
        else -> Way.DONATIONS to "No provider takes donations now"
    },
)

/** What a donation address takes and costs, and who pays it on, in words. */
internal fun donationWords(address: DonationAddress): String {
    val by = address.name ?: address.provider.substringAfter("://").trimEnd('/')
    val fee = listOfNotNull(
        msat(address.feeBaseMsat).takeIf { address.feeBaseMsat > 0u },
        percent(address.feePpm).takeIf { address.feePpm > 0u },
    ).joinToString(" + ")
    val paid = when {
        fee.isEmpty() -> "Paid to you by $by, with no fee."
        else -> "Paid to you by $by, less its fee of $fee."
    }
    return when {
        !address.reachable -> "$paid It isn't answering right now: payers may be refused until it does."
        address.stocked -> paid
        else -> "$paid It can't take donations right now: payers are refused until it can."
    }
}

/**
 * The Lightning Address of the donation address `address` to show and copy: as registered when
 * shown (`registered`, by the LNURL it was registered for), else as kept. The QR code keeps the
 * LNURL, which payers reach without the name.
 */
internal fun donationName(address: DonationAddress, registered: Pair<String, String?>?): String? =
    registered?.takeIf { it.first == address.lnurl }?.let { it.second } ?: address.address

/**
 * What buying the Lightning Address of `address` is offered as, if it is: where a new one costs
 * something, none is registered, and the provider answers.
 */
internal fun buyNameLabel(address: DonationAddress, registered: Pair<String, String?>?): String? =
    "Get a Lightning Address (${msat(address.nameFeeMsat)})".takeIf {
        address.nameFeeMsat > 0u && address.reachable && donationName(address, registered) == null
    }

/** The most characters of an invoice's memo, as the hub takes it. */
internal const val MAX_MEMO = 100

/** What is typed as a memo: its words, one space apart, none if blank. */
internal fun memoOf(typed: String): String? =
    typed.split(Regex("\\s+")).filter { it.isNotEmpty() }.joinToString(" ").take(MAX_MEMO).ifEmpty { null }

/**
 * What the payer of an invoice asked for an amount pays, and what the
 * wallet gets of it, all in msat: in words, those differing from the amount
 * only. A swap provider made it, hubs making none.
 */
internal fun invoiceWords(amount: ULong, asks: ULong, gets: ULong): String? = listOfNotNull(
    "The payer pays ${msat(asks)}".takeIf { asks != amount },
    "You get ${msat(gets)}, the provider's fee taken".takeIf { gets != asks },
).joinToString("\n").ifEmpty { null }

/**
 * What to be paid at, as a QR code and one Copy: the wallet's code, paid in
 * notes, of the identity picked above it; a Lightning invoice any wallet
 * pays; or an address on Bitcoin. Each tab asks its own amount, none
 * reaching another. The other ways, a bearer note to take and a payment
 * file to open are listed under the Other tab. Under the code, what it is
 * and the amount asked, and nothing else. What was received, once said,
 * opens its line of the history (`open`). It opens on `initial` if that is
 * open, else on the wallet's code. While no hub is added the wallet's code
 * is not made, nor shown: Add a hub (`addHub`, Settings' Hubs) stands in its place.
 */
@Composable
internal fun Receive(
    engine: Engine,
    open: (Activity) -> Unit,
    takeFile: (String) -> Unit,
    takeBearer: () -> Unit,
    initial: Way? = null,
    addHub: (() -> Unit)? = null,
    back: () -> Unit,
) {
    val clipboard = LocalClipboard.current
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    // Each way asks its own amount: one's never reaches another's. The memo is the invoice's.
    var codeAmount by rememberSaveable { mutableStateOf<Long?>(null) }
    var lightningAmount by rememberSaveable { mutableStateOf<Long?>(null) }
    var bitcoinAmount by rememberSaveable { mutableStateOf<Long?>(null) }
    var code by remember { mutableStateOf<Code?>(null) }
    var bitcoin by remember { mutableStateOf<Code?>(null) }
    // Looked for once, out of sight: a way to be paid only if found.
    var donations by remember { mutableStateOf<DonationAddress?>(null) }
    var lookingForDonations by remember { mutableStateOf(true) }
    // Its Lightning Address, as registered once shown: by the LNURL shown.
    var registered by remember { mutableStateOf<Pair<String, String?>?>(null) }
    var buyingName by remember { mutableStateOf(false) }
    // The Lightning Address of a bridge account, if one is named.
    var address by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    // A payment handed over as a file, chosen with the system's picker: any type, as a
    // `.licash` file comes as whatever the app holding it says (often octet-stream, or
    // none), told apart by what it holds, then taken as one opened from another app.
    val openFile = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        scope.launch {
            val held = withContext(Dispatchers.IO) {
                runCatching { handedWithin(context.contentResolver, uri) }
                    .onFailure { AppLog.warn("reading a file chosen", it) }
                    .getOrDefault(Handed.Other)
            }
            when (held) {
                is Handed.Payment -> takeFile(held.json)
                Handed.Backup -> error = BACKUP_OPENED
                Handed.Other -> error = NOT_LICASH
            }
        }
    }
    // The amount typed in, in place of the QR code: asked for once done.
    var editing by remember { mutableStateOf(false) }
    var typed by remember { mutableStateOf<Long?>(null) }
    // Said to the payer of an invoice, at a hub that says one: typed with the amount.
    var memo by rememberSaveable { mutableStateOf<String?>(null) }
    var typedMemo by remember { mutableStateOf("") }
    var received by remember { mutableStateOf<String?>(null) }
    // Its line of the history, if known: a tap on what says it opens it.
    var receivedLine by remember { mutableStateOf<Activity?>(null) }
    // Which code to be paid at: 0 the wallet's own, else an extra code's
    // number, separate from it, no one able to tell.
    var codeIndex by rememberSaveable { mutableStateOf(0) }
    var codes by remember { mutableStateOf<List<ExtraCode>>(emptyList()) }
    var pickingCode by rememberSaveable { mutableStateOf(false) }
    var naming by rememberSaveable { mutableStateOf(false) }
    var typedLabel by rememberSaveable { mutableStateOf("") }
    // A new identity being made: seconds, its hubs asked over Tor.
    var creating by remember { mutableStateOf(false) }
    var createError by remember { mutableStateOf<String?>(null) }
    var copied by remember { mutableStateOf(false) }
    // The Other tab's list, in place of a way.
    var listing by rememberSaveable { mutableStateOf(false) }
    // The Other list's Invoice: an invoice with a signed receipt, in place of the way chosen.
    var invoicing by rememberSaveable { mutableStateOf(false) }
    val receipts = rememberReceiptFeed(engine, poll = true)
    val ui by engine.ui.collectAsState()
    // A provider's node makes the invoice, hubs making none: looked for
    // out of sight, unknown (null) until it answers, the last answer kept
    // while asked again.
    var providerLightning by remember { mutableStateOf<Boolean?>(null) }
    LaunchedEffect(ui.hubs) {
        providerLightning = engine.providerTakesLightning().getOrDefault(false)
    }
    val lookingForLightning = providerLightning == null
    val takesLightning = lightningOpen(providerLightning)
    val invoicedBy = "the provider"
    val ways = ways(takesLightning, ui.hubs.any { it.silent }, donations != null, address != null)
    // The way asked for: the wallet's code until one is.
    var chosen by rememberSaveable { mutableStateOf(initial) }
    // Chosen while unknown, and none found since: why, in its place.
    LaunchedEffect(providerLightning) {
        if (providerLightning == false && chosen == Way.LIGHTNING) {
            chosen = null
            editing = false
            error = closedWays(false, true, true, false).find { it.first == Way.LIGHTNING }?.second
        }
    }
    val way = shownWay(chosen, ways)
    val lightning = way == Way.LIGHTNING
    val hubUrls = ui.hubs.map { it.url }
    val codeOpen = licashCodeOpen(ui.loaded, hubUrls.size)
    val noHub = way == Way.CODE && !codeOpen
    // What the way shown asks: its own amount.
    val amount = when (way) {
        Way.LIGHTNING -> lightningAmount
        Way.BITCOIN -> bitcoinAmount
        else -> codeAmount
    }
    val edit = {
        typed = amount
        typedMemo = memo.orEmpty()
        editing = true
    }
    val done = {
        when (way) {
            Way.LIGHTNING -> {
                lightningAmount = typed
                memo = memoOf(typedMemo)
            }
            Way.BITCOIN -> bitcoinAmount = typed
            else -> codeAmount = typed
        }
        editing = false
    }
    // An invoice, made by a hub: for an amount, paid once.
    var invoice by remember { mutableStateOf<LightningInvoice?>(null) }
    val request = invoice?.request?.takeIf { lightning }
    var silentAddress by remember { mutableStateOf<String?>(null) }
    val silent = silentAddress?.takeIf { way == Way.SILENT }
    LaunchedEffect(way == Way.SILENT) {
        if (way == Way.SILENT && silentAddress == null) {
            engine.silentAddress().onSuccess { silentAddress = it }.onFailure { error = explain(it) }
        }
    }
    // No amount, as a silent payment address.
    val anyAmount = way == Way.SILENT || way == Way.DONATIONS || way == Way.ADDRESS
    val shown = when (way) {
        Way.LIGHTNING -> request?.let { way.label to it }
        Way.SILENT -> silent?.let { way.label to it }
        Way.DONATIONS -> donations?.let { way.label to (donationName(it, registered) ?: it.lnurl) }
        Way.ADDRESS -> address?.let { way.label to it }
        Way.CODE -> code?.takeIf { codeOpen }?.let { way.label to it.text }
        Way.BITCOIN -> bitcoin?.address?.let { way.label to it }
    }
    LaunchedEffect(received) {
        codes = engine.codes().getOrDefault(emptyList())
    }
    LaunchedEffect(codeAmount, received, codeIndex, codeOpen, hubUrls) {
        code = null
        error = null
        if (!codeOpen) return@LaunchedEffect
        val asked = codeAmount?.toULong()
        val made = if (codeIndex == 0) engine.code(asked) else engine.extraCode(codeIndex.toUInt(), asked)
        made.onSuccess { code = it }.onFailure { error = explain(it) }
    }
    // Only once asked for: an address handed out is watched from then on,
    // and made again once paid.
    LaunchedEffect(way == Way.BITCOIN, bitcoinAmount, received) {
        bitcoin = null
        if (way != Way.BITCOIN) return@LaunchedEffect
        error = null
        engine.bitcoinCode(bitcoinAmount?.let(::satAsked)?.toULong())
            .onSuccess { bitcoin = it }
            .onFailure { error = explain(it) }
    }
    LaunchedEffect(ui.hubs) {
        lookingForDonations = true
        donations = engine.donationAddress().getOrNull()
        lookingForDonations = false
    }
    LaunchedEffect(Unit) { address = engine.bridgeAddress().getOrNull() }
    // Shown, its provider is kept: the same address shows from then on.
    val shownDonations = donations?.lnurl?.takeIf { way == Way.DONATIONS }
    LaunchedEffect(shownDonations) {
        shownDonations?.let { lnurl -> engine.keepDonationAddress(lnurl).onSuccess { registered = lnurl to it } }
    }
    // Always through the wallet's own, whichever identity the Licash tab shows: an invoice
    // is paid to a one-time address, which no identity changes.
    val memoed = memo?.takeIf { lightning }
    LaunchedEffect(lightning, lightningAmount, memoed) {
        invoice = null
        val asked = lightningAmount?.takeIf { lightning } ?: return@LaunchedEffect
        error = null
        engine.askInvoiceFor(asked.toULong(), memoed)
            .onSuccess { invoice = it }
            .onFailure { error = explain(it) }
    }
    // Followed while shown: its notes taken once it is paid.
    LaunchedEffect(invoice?.hash) {
        val hash = invoice?.hash ?: return@LaunchedEffect
        while (true) {
            delay(FOLLOW_MS)
            val followed = engine.followInvoice(hash).getOrNull() ?: continue
            invoice = followed
            when (followed.state) {
                State.DONE -> {
                    received = "Received ${msat(followed.amountMsat)}"
                    receivedLine = invoiceLine(ui.history, followed)
                    lightningAmount = null
                    memo = null
                    return@LaunchedEffect
                }
                State.FAILED -> {
                    error = "Not paid: ${followed.reason ?: "canceled"}"
                    return@LaunchedEffect
                }
                State.PENDING -> {}
            }
        }
    }
    // Felt as it is said, however it was found paid.
    val feel = rememberFeel()
    LaunchedEffect(received) { if (received != null) feel.confirm() }
    LaunchedEffect(copied) {
        if (copied) {
            delay(COPIED_MS)
            copied = false
        }
    }
    DisposableEffect(Unit) {
        engine.eager = true
        engine.poke()
        onDispose { engine.eager = false }
    }
    LaunchedEffect(Unit) {
        engine.events.collect { event ->
            if (event.received != null) {
                received = event.text
                receivedLine = event.activity
            }
        }
    }
    // Picked on the Licash tab, which it pays.
    val pickIdentity = { index: Int -> codeIndex = index }
    if (pickingCode) {
        Sheet("Which identity", dismiss = { pickingCode = false }) {
            Entry(MAIN_IDENTITY, sub = "The one your contacts know", tag = "code-0") {
                pickingCode = false
                pickIdentity(0)
            }
            codes.forEach { extra ->
                Entry(extra.label, sub = codeWords(extra), tag = "code-${extra.index}") {
                    pickingCode = false
                    pickIdentity(extra.index.toInt())
                }
            }
            Entry("New separate identity", sub = "An address kept apart from your others", tag = "new-code") {
                pickingCode = false
                typedLabel = ""
                createError = null
                naming = true
            }
        }
    }
    if (naming) {
        // Open while it is made, which asks its hubs: closed once made, or why not said under the button.
        Sheet("New separate identity", dismiss = { naming = false }, dismissable = !creating) {
            val create = {
                labelOf(typedLabel)?.takeIf { !creating }?.let { label ->
                    creating = true
                    createError = null
                    scope.launch {
                        engine.addCode(label)
                            .onSuccess { made ->
                                codes = codes + made
                                pickIdentity(made.index.toInt())
                                naming = false
                            }
                            .onFailure { createError = explain(it) }
                        creating = false
                    }
                }
                Unit
            }
            OutlinedTextField(
                value = typedLabel,
                onValueChange = { typedLabel = it.take(MAX_CODE_LABEL) },
                modifier = Modifier.fillMaxWidth().testTag("code-label"),
                singleLine = true,
                label = { Text("Name, only you see it") },
                keyboardOptions = KeyboardOptions(
                    capitalization = KeyboardCapitalization.Sentences,
                    imeAction = ImeAction.Done,
                ),
                keyboardActions = KeyboardActions(onDone = { create() }),
                shape = RoundedCornerShape(14.dp),
            )
            Spacer(Modifier.height(8.dp))
            Text(
                SEPARATE_WORDS,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Spacer(Modifier.height(16.dp))
            BigButton(
                if (creating) "Creating…" else "Create",
                Modifier.fillMaxWidth().testTag("create-code"),
                enabled = labelOf(typedLabel) != null,
                busy = creating,
            ) { create() }
            Waited(rememberWait(creating), Modifier.fillMaxWidth().padding(top = 8.dp), center = true)
            createError?.let { Problem(it) }
            Spacer(Modifier.height(16.dp))
        }
    }
    Column(Modifier.fillMaxSize().padding(horizontal = 24.dp)) {
        TopBar("Receive", back)
        Segmented(TAB_NAMES, tabIndex(way, listing || invoicing), Modifier.fillMaxWidth()) { i ->
            invoicing = false
            if (i == TABS.size) {
                listing = true
                editing = false
                error = null
                return@Segmented
            }
            listing = false
            val tab = TABS[i].first
            if (tab !in ways) {
                // Not open now: why, in place of it.
                error = closedWays(takesLightning, true, true, false, lookingForLightning).find { it.first == tab }?.second
                return@Segmented
            }
            chosen = tab
            error = null
            // An invoice asks for an amount.
            if (tab == Way.LIGHTNING && lightningAmount == null) {
                typed = null
                typedMemo = ""
                editing = true
            } else {
                editing = false
            }
        }
        Column(
            Modifier.fillMaxWidth().weight(1f).verticalScroll(rememberScrollState()),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Spacer(Modifier.height(16.dp))
            IncomingReview(engine, receipts)
            received?.let {
                // Opening its line of the history, once known.
                val line = receivedLine
                Column(
                    Modifier.clip(RoundedCornerShape(20.dp))
                        .then(if (line != null) Modifier.clickable(onClickLabel = "Open") { open(line) } else Modifier)
                        .padding(horizontal = 16.dp, vertical = 4.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Cheer(size = 72.dp)
                    Spacer(Modifier.height(8.dp))
                    Text(
                        it,
                        modifier = Modifier.testTag("received"),
                        style = MaterialTheme.typography.headlineSmall,
                        color = MaterialTheme.colorScheme.primary,
                        textAlign = TextAlign.Center,
                    )
                }
                Spacer(Modifier.height(16.dp))
            }
            if (invoicing) {
                InvoiceMaker(engine, done = { invoicing = false; chosen = null })
                return@Column
            }
            if (listing) {
                Column(Modifier.fillMaxWidth()) {
                    Entry(INVOICE_WAY, sub = INVOICE_WAY_SAYS, tag = "way-invoice") {
                        listing = false
                        invoicing = true
                        error = null
                    }
                    otherWays(ways).forEach { other ->
                        Entry(other.label, sub = other.says, tag = other.tag) {
                            listing = false
                            chosen = other
                            error = null
                        }
                    }
                    val closed = closedWays(
                        takesLightning,
                        ui.hubs.any { it.silent },
                        donations != null,
                        lookingForDonations,
                        lookingForLightning,
                    )
                    otherWays(closed.map { it.first }).forEach { other ->
                        Entry(
                            other.label,
                            sub = closed.first { it.first == other }.second,
                            tag = other.tag + "-closed",
                            color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.6f),
                        )
                    }
                    // A bearer note is pasted or scanned in Send's first step, which a wallet holding nothing reaches from here.
                    Entry("Take a bearer note", tag = "take-bearer", onClick = takeBearer)
                    Entry("Open a payment file", tag = "open-file") { openFile.launch(arrayOf("*/*")) }
                }
                error?.let {
                    Spacer(Modifier.height(8.dp))
                    Text(it, color = MaterialTheme.colorScheme.error, textAlign = TextAlign.Center)
                }
                return@Column
            }
            if (noHub) {
                Text(
                    if (ui.loaded) NO_HUB else LOADING_HUBS,
                    modifier = Modifier.testTag("no-hub"),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
                return@Column
            }
            // Which identity the Licash address is: said where it shows, and picked from there.
            if (way == Way.CODE && !editing) {
                Pill(
                    Icons.Filled.Person,
                    codeName(codeIndex.toUInt(), codes),
                    tag = "which-code",
                    onClick = { pickingCode = true },
                )
                Spacer(Modifier.height(16.dp))
            }
            val pending = !editing && error == null && when {
                lightning -> amount != null && request == null
                way == Way.DONATIONS -> donations == null
                way == Way.ADDRESS -> address == null
                way == Way.SILENT -> silent == null
                else -> (if (way == Way.BITCOIN) bitcoin else code) == null
            }
            val wait = rememberWait(pending)
            // In upper case, which a QR code holds in fewer modules.
            when {
                editing -> {
                    Spacer(Modifier.height(32.dp))
                    AmountField(typed, { typed = it }) { done() }
                    Spacer(Modifier.height(16.dp))
                    if (lightning) {
                        MemoField(typedMemo, invoicedBy, { typedMemo = it }) { done() }
                    }
                }
                lightning && request != null -> QrCode(request.uppercase())
                lightning -> if (amount != null && error == null) Waiting()
                way == Way.DONATIONS -> donations?.let { shownAddress ->
                    QrCode(shownAddress.lnurl)
                    donationName(shownAddress, registered)?.let {
                        Spacer(Modifier.height(8.dp))
                        Text(it, modifier = Modifier.testTag("donation-address"), style = MaterialTheme.typography.bodySmall, textAlign = TextAlign.Center)
                    }
                    // Never bought unasked: paid only on a tap, at most the fee shown.
                    buyNameLabel(shownAddress, registered)?.let { label ->
                        Spacer(Modifier.height(8.dp))
                        BigButton(label, Modifier.testTag("buy-donation-address"), quiet = true, enabled = !buyingName, busy = buyingName) {
                            buyingName = true
                            scope.launch {
                                engine.buyDonationAddress(shownAddress.lnurl, shownAddress.nameFeeMsat)
                                    .onSuccess { registered = shownAddress.lnurl to it; error = null }
                                    .onFailure { error = explain(it) }
                                buyingName = false
                            }
                        }
                    }
                }
                way == Way.ADDRESS -> address?.let {
                    QrCode("lightning:$it")
                    Spacer(Modifier.height(8.dp))
                    Text(it, modifier = Modifier.testTag("lightning-address"), style = MaterialTheme.typography.bodySmall, textAlign = TextAlign.Center)
                }
                way == Way.SILENT -> when (silent) {
                    null -> if (error == null) Waiting()
                    else -> {
                        QrCode(silent.uppercase())
                        Spacer(Modifier.height(8.dp))
                        Text(
                            silent,
                            modifier = Modifier.testTag("silent"),
                            style = MaterialTheme.typography.bodySmall,
                            textAlign = TextAlign.Center,
                        )
                    }
                }
                way == Way.BITCOIN -> when (val address = bitcoin?.address) {
                    null -> if (error == null) Waiting()
                    else -> {
                        QrCode(bareQr(address, bitcoinAmount?.let(::satAsked)))
                        Spacer(Modifier.height(8.dp))
                        Text(
                            address,
                            modifier = Modifier.testTag("bitcoin-address"),
                            style = MaterialTheme.typography.bodySmall,
                            textAlign = TextAlign.Center,
                        )
                    }
                }
                else -> when (val made = code) {
                    null -> if (error == null) Waiting()
                    else -> QrCode(made.qr)
                }
            }
            if (!editing) Waited(wait, Modifier.fillMaxWidth().padding(top = 8.dp), center = true)
            error?.let {
                Spacer(Modifier.height(8.dp))
                Text(it, color = MaterialTheme.colorScheme.error, textAlign = TextAlign.Center)
            }
            Spacer(Modifier.height(16.dp))
            if (!editing) {
                Text(
                    way.label,
                    modifier = Modifier.testTag("way"),
                    style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Spacer(Modifier.height(4.dp))
                Text(
                    withFraction(when {
                        way == Way.SILENT -> "Any amount, onchain"
                        way == Way.ADDRESS -> "Any amount"
                        way == Way.DONATIONS -> donations?.let { "${msat(it.minMsat)} to ${msat(it.maxMsat)}" } ?: "Any amount"
                        way == Way.BITCOIN -> amount?.let { sat(satAsked(it).toULong()) } ?: "Any amount"
                        else -> amount?.let { msat(it.toULong()) } ?: if (lightning) "Choose an amount" else "Any amount"
                    }),
                    modifier = Modifier.testTag("asking"),
                    style = MaterialTheme.typography.titleMedium,
                )
                memoed?.let {
                    Spacer(Modifier.height(4.dp))
                    Text(
                        "\u201c$it\u201d",
                        modifier = Modifier.testTag("memo"),
                        style = MaterialTheme.typography.bodyMedium,
                        textAlign = TextAlign.Center,
                    )
                }
            }
            // What the payer pays and the wallet gets, and what the hub is waiting for: nothing else.
            val made = invoice?.takeIf { request != null }
            val paying = made?.asksMsat?.let { asks -> amount?.let { invoiceWords(it.toULong(), asks, made.amountMsat) } }
            val waits = invoice?.reason?.takeIf { lightning && amount != null && request == null }
            val says = when (way) {
                Way.SILENT -> "Found once in a block. Each payment lands at an address of its own."
                Way.BITCOIN -> "Arrives once in a block, about ${span(1, LocalBlockSeconds.current)}."
                Way.DONATIONS -> donations?.let { donationWords(it) }
                Way.ADDRESS -> "Paid into your bridge account, held on its operator's word."
                else -> paying ?: waits
            }
            says?.let {
                Text(
                    it,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
            }
            if (silentNeedsHub(way, ui.loaded, hubUrls.size)) {
                Text(
                    SILENT_NEEDS_HUB,
                    modifier = Modifier.padding(top = 8.dp).testTag("silent-needs-hub"),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
                if (addHub != null && !editing) {
                    TextButton(onClick = addHub, modifier = Modifier.testTag("add-hub")) { Text("Add a hub") }
                }
            }
            invoiceOnlineWords(way, request).takeIf { !editing }?.let {
                Text(
                    it,
                    modifier = Modifier.padding(top = 8.dp).testTag("invoice-online"),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
            }
            if (!editing) {
                Text(
                    senderWords(way, test = ui.network != Network.BITCOIN),
                    modifier = Modifier.padding(top = 8.dp).testTag("receive-senders"),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
            }
        }
        Row(Modifier.padding(vertical = 24.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            if (listing || invoicing) {
                // The list has no amount to ask or code to copy, nor has an invoice, which has its own buttons.
            } else if (noHub) {
                // No code to copy or amount to ask: a hub to add, once the hubs are known.
                if (ui.loaded && addHub != null) {
                    BigButton("Add a hub", Modifier.weight(1f).testTag("add-hub"), onClick = addHub)
                }
            } else if (editing) {
                BigButton("Cancel", Modifier.weight(1f), quiet = true) { editing = false }
                BigButton("Done", Modifier.weight(1f).testTag("done")) { done() }
            } else {
                // A silent payment address or a donation one asks for no amount.
                if (lightning && lightningAmount != null) {
                    // Nothing is canceled at the provider: the invoice replaced expires on its own.
                    BigButton("New invoice", Modifier.weight(1f).testTag("new-invoice"), quiet = true) {
                        lightningAmount = null
                        memo = null
                        typed = null
                        typedMemo = ""
                        editing = true
                    }
                } else if (!anyAmount) {
                    BigButton("Amount", Modifier.weight(1f).testTag("set-amount"), quiet = true, onClick = edit)
                }
                BigButton(if (copied) "Copied" else "Copy", Modifier.weight(1f).testTag("copy"), enabled = shown != null) {
                    shown?.let { (label, text) ->
                        val clip = ClipData.newPlainText(label, text)
                        scope.launch { clipboard.setClipEntry(ClipEntry(clip)) }
                        copied = true
                    }
                }
            }
        }
    }
}

/**
 * A memo for the invoice, typed under its amount: its payer reads it, and so
 * do `by`, the hub or provider making it, and its Lightning node, which the
 * words under it say.
 */
@Composable
private fun MemoField(memo: String, by: String, onMemo: (String) -> Unit, done: () -> Unit) {
    OutlinedTextField(
        value = memo,
        onValueChange = { onMemo(it.take(MAX_MEMO)) },
        modifier = Modifier.fillMaxWidth().testTag("memo-field"),
        singleLine = true,
        label = { Text("Memo (optional)") },
        keyboardOptions = KeyboardOptions(
            capitalization = KeyboardCapitalization.Sentences,
            imeAction = ImeAction.Done,
        ),
        keyboardActions = KeyboardActions(onDone = { done() }),
        shape = RoundedCornerShape(14.dp),
    )
    Spacer(Modifier.height(4.dp))
    Text(
        "The payer sees it, and so do $by and its Lightning node.",
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        textAlign = TextAlign.Center,
    )
    Spacer(Modifier.height(16.dp))
}

/** What a separate code is, said where one is made. */
internal const val SEPARATE_WORDS =
    "An address of its own to be paid at, kept apart from your other identities by the wallet. " +
        "Your hub still handles every payment to it, and whoever you give it to may link it to you. " +
        "Payments to it move to your balance, less a hub fee."

/** The wallet's own code, as an identity: the one its contacts know. */
internal const val MAIN_IDENTITY = "Main identity"

/** What an extra code took, in words. */
internal fun codeWords(code: ExtraCode): String = when (code.payments) {
    0u -> "Anonymous, nothing received yet"
    1u -> "Anonymous, 1 payment received"
    else -> "Anonymous, ${code.payments} payments received"
}

/** Where a QR code shows once made. */
@Composable
private fun Waiting() {
    Box(
        Modifier.widthIn(max = 316.dp).fillMaxWidth().aspectRatio(1f),
        contentAlignment = Alignment.Center,
    ) { CircularProgressIndicator() }
}

/**
 * The line of the history of `invoice`, paid: as the history has it, else
 * as the invoice says until the history does (its page reads it from the
 * history as it comes).
 */
internal fun invoiceLine(history: List<Activity>, invoice: LightningInvoice): Activity =
    history.find { it.kind == Kind.INVOICE && it.id == invoice.hash } ?: Activity(
        id = invoice.hash,
        kind = Kind.INVOICE,
        state = State.DONE,
        amountMsat = invoice.amountMsat,
        feeMsat = 0uL,
        detail = invoice.hub,
        at = null,
    )
