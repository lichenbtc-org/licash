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
import org.licash.core.SendableCoin
import org.licash.wallet.Engine
import org.licash.wallet.Ui
import org.licash.wallet.explain
import org.licash.wallet.feeOf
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
internal const val COINS_INSTEAD_SAYS = "No one can pay out onchain right now. Try later, or send a coin you hold onchain from the Onchain page."
internal const val COINS_INSTEAD_ACTION = "See coins"

/** What a coin held onchain can do in Licash, said on its sheet. */
internal const val COIN_USE_SAYS = "Open a contract with it to use it in Licash."

/** A coin's row: its amount, and under it "Arriving" while it is in no block (the core lists only coins found in one). */
internal data class CoinRow(val title: String, val sub: String?)

internal fun coinRow(coin: SendableCoin) = CoinRow(sat(coin.value), if (coin.height > 0u) null else "Arriving")

internal data class QuoteRow(val label: String, val value: String, val tag: String)

/** What the quote shows, in order: what they get, the fee with its share of the coin, and where to. */
internal fun coinQuoteRows(quote: CoinSendQuote): List<QuoteRow> = listOf(
    QuoteRow("They get", sat(quote.pays), "coin-pays"),
    QuoteRow("Fee", feeOf(quote.fee, quote.pays + quote.fee), "coin-fee"),
    QuoteRow("To", shortAddress(quote.to), "coin-to"),
)

/** How sending ended: `done` with the amount, or under way (not a failure) while the network has not taken it. */
internal data class CoinOutcome(val done: Boolean, val title: String, val line: String)

internal fun coinSentOutcome(sent: CoinSent, quote: CoinSendQuote) =
    if (sent.sent) CoinOutcome(true, "Sent", sat(quote.pays)) else CoinOutcome(false, "Sending", COIN_SENDING_SAYS)

/** The button, on a page about a payment to an address that Licash cannot make now, to the coins that can be sent whole instead. */
internal const val SEE_COINS = "Send a coin onchain instead"

/** Whether a payout that failed is told to look at the coins instead: no swap provider pays it out, or no hub holds notes to pay it from, and a coin can be sent whole. */
internal fun coinsInstead(e: Throwable, coins: Int): Boolean = (noPayout(e) || noNotesHeld(e)) && coins > 0

/** Sending `coin` whole: the address first, then what it costs, then sent. */
@Composable
internal fun SendCoinSheet(engine: Engine, coin: SendableCoin, dismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    val clipboard = LocalClipboard.current
    val feel = rememberFeel()
    var address by remember { mutableStateOf("") }
    var quote by remember { mutableStateOf<CoinSendQuote?>(null) }
    var sent by remember { mutableStateOf<CoinSent?>(null) }
    var sending by remember { mutableStateOf(false) }
    var scanning by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val wait = rememberWait(sending, failed = error != null)
    // An address typed again is a new one to review: the quote shown was of the last.
    fun edit(text: String) {
        address = text
        quote = null
        error = null
    }
    Sheet(COIN_SEND_TITLE, dismiss = dismiss, dismissable = !sending) {
        val done = sent
        val shown = quote
        if (done != null && shown != null) {
            val outcome = coinSentOutcome(done, shown)
            Column(Modifier.testTag("send-coin-outcome")) {
                Text(outcome.title, modifier = Modifier.testTag("send-coin-result"), style = MaterialTheme.typography.headlineSmall)
                Say(outcome.line)
                BigButton("Done", Modifier.fillMaxWidth().testTag("send-coin-done"), onClick = dismiss)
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
                enabled = !sending,
                label = { Text("Address") },
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Done),
                shape = RoundedCornerShape(14.dp),
            )
            Spacer(Modifier.height(12.dp))
            if (shown != null) {
                coinQuoteRows(shown).forEach { row ->
                    Line(row.label, row.value, tag = row.tag, share = null)
                }
                Spacer(Modifier.height(8.dp))
                Say(COIN_SEND_FINAL)
            }
            error?.let { Problem(it) }
            if (shown != null) {
                BigButton(
                    if (sending) "Sending…" else "Send",
                    Modifier.fillMaxWidth().testTag("send-coin-confirm"),
                    busy = sending,
                ) {
                    sending = true
                    error = null
                    scope.launch {
                        engine.sendCoin(coin.coin, shown.to, shown.feeRate)
                            .onSuccess { sent = it; feel.confirm() }
                            .onFailure { error = explain(it); feel.reject() }
                        sending = false
                    }
                }
                Waited(wait)
            } else {
                BigButton("Review", Modifier.fillMaxWidth().testTag("send-coin-review"), enabled = address.isNotBlank()) {
                    error = null
                    scope.launch {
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
