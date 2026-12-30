package org.licash.wallet.ui

import androidx.compose.foundation.layout.Column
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
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import org.licash.core.Activity
import org.licash.core.CoinSendQuote
import org.licash.core.CoinSent
import org.licash.core.LicashException
import org.licash.core.SendableCoin
import org.licash.wallet.Engine
import org.licash.wallet.Ui
import org.licash.wallet.explain
import org.licash.wallet.feeOf
import org.licash.wallet.noHub
import org.licash.wallet.noNotesHeld
import org.licash.wallet.noPayout
import org.licash.wallet.sat

// Sending one coin onchain, whole, to an address of the person's choosing:
// the way out that needs no hub and no swap provider. The coin goes alone
// and nothing comes back, so that nothing else shows on the chain. A sheet
// over Money's onchain page: the address, what it costs, then sent, or
// under way while Bitcoin has not taken it. The view's send-coin.tsx and
// coin-send-logic.ts say the same.

internal const val COIN_SEND_TITLE = "Send this coin onchain"
internal const val COIN_SEND_SAYS = "The whole coin goes to one address, the fee taken from it. Nothing is left over."
internal const val COIN_SEND_FINAL = "Onchain payments cannot be undone."

/** Said of a spend the network has not taken yet: the wallet broadcasts it again by itself. */
internal const val COIN_SENDING_SAYS = "Bitcoin did not take it yet. The app tries again on its own."

/** Said before a coin held back for a forced close's fees is sent: not only by color, it is a line of its own. */
internal const val COIN_FEE_COIN_SAYS = "This coin pays the fees if a contract has to be closed without the hub. " +
    "Without it, a forced close may have to wait for another coin."

/** The same where a contract holds no reserve of hers (`noReserve`): her coins alone pay for forcing it closed. */
internal const val COIN_FEE_COIN_NO_RESERVE_SAYS = "This coin pays the fees if a contract has to be closed without the hub, " +
    "and a contract of yours has no reserve to pay them. Without onchain coins you can't force it closed at all, " +
    "and if the hub fails to close it you would have to add coins by its deadline."

/** The warning to show before sending `coin`, if it is the coin held back for fees. */
internal fun coinWarning(coin: SendableCoin, noReserve: Boolean = false): String? =
    (if (noReserve) COIN_FEE_COIN_NO_RESERVE_SAYS else COIN_FEE_COIN_SAYS).takeIf { coin.feeCoin }

/** The group of the coins that can be sent, on the onchain page. */
internal const val COINS_GROUP = "Coins"

internal const val COINS_INSTEAD_TITLE = "Can't send onchain from Licash now"

/** What a coin held onchain can do in Licash, said on its sheet. */
internal const val COIN_USE_SAYS = "Open a contract with it to use it in Licash."

/** A coin's row: its amount, and under it "Arriving" while it is in no block (the core lists only coins found in one). */
internal data class CoinRow(val title: String, val sub: String?)

internal fun coinRow(coin: SendableCoin) = CoinRow(sat(coin.value), if (coin.height > 0u) null else "Arriving")

internal data class QuoteRow(val label: String, val value: String, val tag: String)

/** What the quote shows, in order: what they get, the fee with its share of the coin, and where to, whole: to check against what was given. */
internal fun coinQuoteRows(quote: CoinSendQuote): List<QuoteRow> = listOf(
    QuoteRow("They get", sat(quote.pays), "coin-pays"),
    QuoteRow("Fee", feeOf(quote.fee, quote.pays + quote.fee), "coin-fee"),
    QuoteRow("To", quote.to, "coin-to"),
)

/** How sending ended: `done` with the amount, or under way (not a failure) while the network has not taken it. */
internal data class CoinOutcome(val done: Boolean, val title: String, val line: String)

internal fun coinSentOutcome(sent: CoinSent, quote: CoinSendQuote) =
    if (sent.sent) CoinOutcome(true, "Sent", sat(quote.pays)) else CoinOutcome(false, "Sending", COIN_SENDING_SAYS)

/** The button, on a page about a payment to an address that Licash cannot make now, to the coins that can be sent whole instead. */
internal const val SEE_COINS = "Send a coin onchain instead"

/** Whether a payout that failed is told to look at the coins instead: no swap provider pays it out, or no hub holds notes to pay it from, and a coin can be sent whole. */
internal fun coinsInstead(e: Throwable, coins: Int): Boolean = (noPayout(e) || noNotesHeld(e)) && coins > 0

/**
 * A payment to an onchain address that Licash could not make, kept to send
 * a coin there instead: its `address` as scanned, and `asked`, in sat, if
 * an amount was (none: everything).
 */
internal data class CoinTarget(val address: String, val asked: ULong?)

/**
 * Whether a payout's failure is one a coin sent whole answers: no provider,
 * no notes, an amount outside what providers pay, or too little in the
 * balance. Not a payment under way, nor any other failure.
 */
internal fun coinFallback(e: Throwable): Boolean =
    e is LicashException.Insufficient || e is LicashException.OutsideRange || noHub(e) || noPayout(e) || noNotesHeld(e) ||
        (e is LicashException.Invalid && e.reason.startsWith("Can't send from the ") && e.reason.endsWith(" at this hub after fees."))

internal const val COIN_ASKED_ALL = "Everything"

internal const val COINS_INSTEAD_SAYS = "You can send a whole coin you hold onchain with no hub or provider."
internal const val COINS_INSTEAD_ACTION = "See coins"

internal const val COIN_INSTEAD_SAYS = "A coin goes whole to this address: it can't be split or combined, " +
    "so it may be more or less than you asked. You review it before it is sent."

internal const val COIN_NONE_FIT = "No coin you hold can be sent here now."

/** What a coin sends against what was asked: `value` as a row says it, `says` in a sentence when it is not exactly that. */
internal data class CoinGap(val value: String, val says: String?)

internal fun coinGap(pays: ULong, asked: ULong?): CoinGap = when {
    asked == null -> CoinGap("Only this coin", "You asked to send everything. This sends only this coin, ${sat(pays)}.")
    pays == asked -> CoinGap("None", null)
    pays > asked -> (pays - asked).let { CoinGap("${sat(it)} more", "This sends ${sat(it)} more than the ${sat(asked)} you asked.") }
    else -> (asked - pays).let { CoinGap("${sat(it)} less", "This sends ${sat(it)} less than the ${sat(asked)} you asked.") }
}

/** A coin that can be sent whole, with what sending it comes to. */
internal class CoinPick(val coin: SendableCoin, val quote: CoinSendQuote)

/** A pick's row: what the address would get, and under it the coin, its fee and the difference to what was asked. */
internal fun coinPickRow(pick: CoinPick, asked: ULong?): CoinRow {
    val gap = coinGap(pick.quote.pays, asked).value
    return CoinRow(sat(pick.quote.pays), "From a ${sat(pick.coin.value)} coin, fee ${sat(pick.quote.fee)}. Difference: $gap")
}

/**
 * The coins to choose from for `target`, each with its quote: the largest
 * first, only those the network can carry whole to the address. If none,
 * the first reason, else [COIN_NONE_FIT].
 */
@Composable
private fun rememberPicks(engine: Engine, target: CoinTarget): Pair<List<CoinPick>, String?>? {
    var found by remember(target) { mutableStateOf<Pair<List<CoinPick>, String?>?>(null) }
    LaunchedEffect(target) {
        val coins = engine.sendableCoins().getOrElse { found = emptyList<CoinPick>() to explain(it); return@LaunchedEffect }
        val quoted = coins.map { it to engine.coinSendQuote(it.coin, target.address) }
        val picks = quoted.mapNotNull { (coin, quote) -> quote.getOrNull()?.let { CoinPick(coin, it) } }
        found = picks to quoted.firstNotNullOfOrNull { it.second.exceptionOrNull() }?.let { explain(it) }
    }
    return found
}

/**
 * The coins that can go to `target` instead, to choose one from; the one
 * chosen opens [SendCoinSheet] at that address, never sent unreviewed.
 * `done` is told once a coin is sent, `dismiss` if none is.
 */
@Composable
internal fun SendCoinInstead(engine: Engine, target: CoinTarget, dismiss: () -> Unit, done: () -> Unit) {
    var picked by remember(target) { mutableStateOf<SendableCoin?>(null) }
    val coin = picked
    if (coin != null) {
        SendCoinSheet(engine, coin, dismiss, target, back = { picked = null }, done = done)
        return
    }
    val found = rememberPicks(engine, target)
    Sheet(SEE_COINS, dismiss = dismiss) {
        Column(Modifier.testTag("coin-instead")) {
            Say(COIN_INSTEAD_SAYS)
            Line("To", shortAddress(target.address), tag = "coin-instead-to", share = null)
            Line("You asked", target.asked?.let { sat(it) } ?: COIN_ASKED_ALL, tag = "coin-instead-asked", share = null)
            Spacer(Modifier.height(8.dp))
            when {
                found == null -> Say("Looking at your coins…")
                found.first.isEmpty() -> Column(Modifier.testTag("coin-instead-none")) { Say(found.second ?: COIN_NONE_FIT) }
                else -> Group(COINS_GROUP) {
                    found.first.forEachIndexed { i, pick ->
                        if (i > 0) Divider()
                        val row = coinPickRow(pick, target.asked)
                        Entry(row.title, sub = row.sub, tag = "coin-pick", onClick = { picked = pick.coin })
                    }
                }
            }
            Spacer(Modifier.height(12.dp))
            BigButton("Cancel", Modifier.fillMaxWidth().testTag("coin-instead-cancel"), quiet = true, onClick = dismiss)
        }
    }
}

/**
 * Sending `coin` whole: the address first, then what it costs, then sent.
 * With a `target`, the address of a payment Licash could not make: kept as
 * it is, its quote read at once, and what the coin sends set against what was
 * asked, to confirm; `back` then returns to the coins to choose another. A
 * sent coin ends it through `done`, whichever way the sheet is left.
 */
@Composable
internal fun SendCoinSheet(
    engine: Engine,
    coin: SendableCoin,
    dismiss: () -> Unit,
    target: CoinTarget? = null,
    back: (() -> Unit)? = null,
    done: () -> Unit = dismiss,
) {
    val scope = rememberCoroutineScope()
    val clipboard = LocalClipboard.current
    val feel = rememberFeel()
    var address by remember { mutableStateOf(target?.address.orEmpty()) }
    var quote by remember { mutableStateOf<CoinSendQuote?>(null) }
    var sent by remember { mutableStateOf<CoinSent?>(null) }
    var sending by remember { mutableStateOf(false) }
    var scanning by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var reading by remember { mutableStateOf(target != null) }
    val wait = rememberWait(sending || reading, failed = error != null)
    val progress = rememberActionProgress()
    SettleActions(progress, sending || reading, failed = error != null, owner = "coin-send")
    // An address typed again is a new one to review: the quote shown was of the last.
    fun edit(text: String) {
        address = text
        quote = null
        error = null
    }
    fun read(to: String) {
        error = null
        reading = true
        scope.launch(progress.begin()) {
            engine.coinSendQuote(coin.coin, to)
                .onSuccess { quote = it }
                .onFailure { error = explain(it) }
            reading = false
        }
    }
    LaunchedEffect(target) { target?.let { read(it.address) } }
    val leave = { if (sent != null) done() else dismiss() }
    Sheet(COIN_SEND_TITLE, dismiss = leave, dismissable = !sending) {
        val finished = sent
        val shown = quote
        if (finished != null && shown != null) {
            val outcome = coinSentOutcome(finished, shown)
            Column(Modifier.testTag("send-coin-outcome")) {
                Text(outcome.title, modifier = Modifier.testTag("send-coin-result"), style = MaterialTheme.typography.headlineSmall)
                Say(outcome.line)
                BigButton("Done", Modifier.fillMaxWidth().testTag("send-coin-done"), onClick = leave)
            }
            return@Sheet
        }
        Column(Modifier.testTag("send-coin")) {
            Say(COIN_SEND_SAYS)
            coinWarning(coin, anyNoReserve(engine.ui.value.contracts))?.let { Column(Modifier.testTag("send-coin-fee-coin")) { Say(it) } }
            OutlinedTextField(
                value = address,
                onValueChange = { edit(it) },
                modifier = Modifier.fillMaxWidth().testTag("send-coin-address"),
                enabled = !sending && target == null,
                label = { Text("Address") },
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Done),
                shape = RoundedCornerShape(14.dp),
            )
            Spacer(Modifier.height(12.dp))
            if (shown != null) {
                coinQuoteRows(shown).forEach { row ->
                    Line(row.label, row.value, tag = row.tag, share = null)
                }
                if (target != null) {
                    val gap = coinGap(shown.pays, target.asked)
                    Line("You asked", target.asked?.let { sat(it) } ?: COIN_ASKED_ALL, tag = "coin-asked", share = null)
                    Line("Difference", gap.value, tag = "coin-gap", share = null)
                    gap.says?.let {
                        Spacer(Modifier.height(8.dp))
                        Column(Modifier.testTag("coin-gap-says")) { Say(it) }
                    }
                }
                Spacer(Modifier.height(8.dp))
                Say(COIN_SEND_FINAL)
            }
            error?.let { Problem(it) }
            if (shown != null) {
                BigButton(
                    if (sending) "Sending…" else if (target != null) "Send ${sat(shown.pays)}" else "Send",
                    Modifier.fillMaxWidth().testTag("send-coin-confirm"),
                    busy = sending,
                ) {
                    sending = true
                    error = null
                    scope.launch(progress.begin()) {
                        engine.sendCoin(coin.coin, shown.to, shown.feeRate)
                            .onSuccess { sent = it; feel.confirm() }
                            .onFailure { error = explain(it); feel.reject() }
                        sending = false
                    }
                }
                Waited(wait, progress = progress)
                if (back != null && !sending) {
                    Spacer(Modifier.height(12.dp))
                    BigButton("Choose another coin", Modifier.fillMaxWidth().testTag("send-coin-another"), quiet = true, onClick = back)
                }
            } else if (target != null) {
                Waited(wait, progress = progress)
                if (!reading) BigButton("Try again", Modifier.fillMaxWidth().testTag("send-coin-retry")) { read(target.address) }
                if (back != null) {
                    Spacer(Modifier.height(12.dp))
                    BigButton("Choose another coin", Modifier.fillMaxWidth().testTag("send-coin-another"), quiet = true, onClick = back)
                }
            } else {
                BigButton("Review", Modifier.fillMaxWidth().testTag("send-coin-review"), enabled = address.isNotBlank()) {
                    error = null
                    scope.launch(progress.begin()) {
                        engine.coinSendQuote(coin.coin, address.trim())
                            .onSuccess { quote = it }
                            .onFailure { error = explain(it) }
                    }
                }
                Spacer(Modifier.height(12.dp))
                BigButton("Paste", Modifier.fillMaxWidth().testTag("send-coin-paste"), quiet = true) {
                    scope.launch {
                        val clip = clipboard.getClipEntry()?.clipData
                        clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString()?.trim()
                            ?.takeIf { it.isNotEmpty() }?.let { edit(it) }
                    }
                }
                Spacer(Modifier.height(12.dp))
                BigButton(
                    if (scanning) "Stop scanning" else "Scan a QR code",
                    Modifier.fillMaxWidth().testTag("send-coin-scan"),
                    quiet = true,
                ) { scanning = !scanning }
                if (scanning) {
                    Spacer(Modifier.height(12.dp))
                    Scanner(Modifier.fillMaxWidth().aspectRatio(1f).clip(RoundedCornerShape(24.dp))) {
                        scanning = false
                        edit(it.trim())
                    }
                }
            }
        }
    }
}

/** Which of a coin's sheets shows: only one at a time, a choice there switching to its own. */
private enum class CoinView { COIN, SEND, MOVE }

/**
 * A coin's sheet, opened from its row on the onchain page: two ways to use
 * it, sending it onchain or opening a contract with it ([MoveCoinSheet]), which
 * asks where and how. A move made opens its page, to follow it (`open`); a
 * contract opened shows its hub's page (`toHub`).
 */
@Composable
internal fun CoinSheet(
    engine: Engine,
    ui: Ui,
    coin: SendableCoin,
    open: (Activity) -> Unit,
    toHub: (String) -> Unit,
    dismiss: () -> Unit,
) {
    var view by remember { mutableStateOf(CoinView.COIN) }
    when (view) {
        CoinView.SEND -> SendCoinSheet(engine, coin, dismiss)
        CoinView.MOVE -> MoveCoinSheet(engine, ui, listOf(coin), dismiss, toHub) {
            dismiss()
            open(it)
        }
        CoinView.COIN -> Sheet(sat(coin.value), dismiss = dismiss) {
            Column(Modifier.testTag("coin-sheet")) {
                // With no hub to move it to, there is no way left: said instead.
                val hubless = ui.hubs.isEmpty()
                Say(if (hubless) MOVE_COIN_NO_HUB else COIN_USE_SAYS)
                BigButton("Send onchain", Modifier.fillMaxWidth().testTag("coin-send"), quiet = true) {
                    view = CoinView.SEND
                }
                Spacer(Modifier.height(8.dp))
                BigButton("Open a contract", Modifier.fillMaxWidth().testTag("move-in"), enabled = !hubless, quiet = true) {
                    view = CoinView.MOVE
                }
            }
        }
    }
}
