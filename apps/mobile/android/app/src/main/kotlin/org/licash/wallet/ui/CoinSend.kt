package org.licash.wallet.ui

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.FilterChip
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
import org.licash.core.ContractQuote
import org.licash.core.DepositCoin
import org.licash.core.NoOffer
import org.licash.core.SendableCoin
import org.licash.wallet.Engine
import org.licash.wallet.Ui
import org.licash.wallet.behind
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

/** The warning to show before sending `coin`, if it is the coin held back for fees. */
internal fun coinWarning(coin: SendableCoin): String? = COIN_FEE_COIN_SAYS.takeIf { coin.feeCoin }

/** The group of the coins that can be sent, on the onchain page. */
internal const val COINS_GROUP = "Coins"

internal const val MOVE_COIN_TITLE = "Move without protection"

/** Said before a coin moves to the hub with no contract to recover it: the risk, in words. */
internal const val MOVE_COIN_SAYS = "In your balance, it is held at your hub: if the hub fails or refuses to pay, " +
    "it is lost. A contract recovers it onchain instead. The coin moves in whole, never joined with another."
internal const val MOVE_COIN_CHOOSE = "Coin"

internal fun moveCoinLabel(coin: SendableCoin) = "Move ${sat(coin.value)}"

/** The coin moved when none is chosen: the largest (the first of equals). */
internal fun largestCoin(coins: List<SendableCoin>): SendableCoin? =
    coins.fold(null as SendableCoin?) { best, c -> if (best == null || c.value > best.value) c else best }

/**
 * What a coin's sheet says of a contract for it: `Open` it (the offer is
 * quoted and a contract takes this coin whole), `NoFit` (offered, but none
 * takes this coin whole), `NotOffered` with the reason as far as the wallet
 * found (null before it looked), or nothing while a contract is being opened.
 */
internal sealed interface CoinContract {
    data class Open(val quote: ContractQuote) : CoinContract
    data object NoFit : CoinContract
    data class NotOffered(val why: NoOffer?) : CoinContract
}

internal fun coinContract(
    offer: ContractQuote?,
    noOffer: NoOffer?,
    opening: Boolean,
    coin: SendableCoin,
    // The coins a contract takes whole ([fitting] needs the native library, so a test names them).
    fits: (ContractQuote) -> List<DepositCoin> = ::fitting,
): CoinContract? = when {
    opening -> null
    offer == null -> CoinContract.NotOffered(noOffer)
    fits(offer).any { it.outpoint == coin.coin } -> CoinContract.Open(offer)
    else -> CoinContract.NoFit
}

internal const val COINS_INSTEAD_TITLE = "Can't send onchain from Licash right now"
internal const val COINS_INSTEAD_SAYS = "Your bitcoin onchain can be sent from Money, one coin at a time."
internal const val COINS_INSTEAD_ACTION = "See coins"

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
    val wait = rememberWait(sending)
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
            coinWarning(coin)?.let { Column(Modifier.testTag("send-coin-fee-coin")) { Say(it) } }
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

/**
 * Moving a coin to Licash with no contract to recover it, said in words
 * first. One coin moves whole: `coins` has her choose among several (the
 * largest at first), else the one is fixed. Stays open on its work, and on
 * why it failed. The view's coin-sheet.tsx says the same.
 */
@Composable
internal fun MoveCoinSheet(engine: Engine, coins: List<SendableCoin>, dismiss: () -> Unit, moved: (Activity) -> Unit) {
    val scope = rememberCoroutineScope()
    val feel = rememberFeel()
    var chosen by remember { mutableStateOf(largestCoin(coins)?.coin) }
    var moving by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val wait = rememberWait(moving)
    // A coin spent meanwhile is no longer there to be chosen: the largest left.
    val coin = coins.find { it.coin == chosen } ?: largestCoin(coins) ?: return
    Sheet(MOVE_COIN_TITLE, dismiss = dismiss, dismissable = !moving) {
        Column(Modifier.testTag("move-coin")) {
            Say(MOVE_COIN_SAYS)
            if (coins.size > 1) {
                Text(MOVE_COIN_CHOOSE, modifier = Modifier.padding(top = 8.dp), style = MaterialTheme.typography.bodyLarge)
                Row(Modifier.horizontalScroll(rememberScrollState())) {
                    for (c in coins) {
                        FilterChip(
                            selected = c.coin == coin.coin,
                            onClick = { chosen = c.coin },
                            enabled = !moving,
                            label = { Text(sat(c.value)) },
                            modifier = Modifier.padding(end = 8.dp).testTag("move-coin-choice"),
                        )
                    }
                }
            }
            coinWarning(coin)?.let { Column(Modifier.testTag("move-coin-fee-coin")) { Say(it) } }
            error?.let { Problem(it) }
            Spacer(Modifier.height(12.dp))
            BigButton(
                moveCoinLabel(coin),
                Modifier.fillMaxWidth().testTag("move-in-anyway"),
                danger = true,
                busy = moving,
            ) {
                moving = true
                error = null
                scope.launch {
                    engine.moveCoin(coin.coin)
                        .onSuccess {
                            feel.confirm()
                            moved(it)
                        }
                        .onFailure {
                            error = explain(it)
                            feel.reject()
                        }
                    moving = false
                }
            }
            Waited(wait)
        }
    }
}

/** Which of a coin's sheets shows: only one at a time, a choice there switching to its own. */
private enum class CoinView { COIN, OPEN, SEND, MOVE }

/**
 * A coin's sheet, opened from its row on the onchain page: a contract with
 * it (or why none is offered), sending it onchain, or moving it without
 * protection. The coin is the subject of each, so none picks one for her.
 * `go` shows a hub's page.
 */
@Composable
internal fun CoinSheet(engine: Engine, ui: Ui, coin: SendableCoin, go: (String?) -> Unit, dismiss: () -> Unit) {
    var view by remember { mutableStateOf(CoinView.COIN) }
    val contract = coinContract(ui.offer, ui.noOffer, ui.opening != null, coin)
    when {
        view == CoinView.OPEN && contract is CoinContract.Open ->
            // Opened for this coin, so it is only closed, never declined.
            OfferSheet(engine, contract.quote, !behind(ui), coin = coin.coin, dismiss = dismiss)
        view == CoinView.SEND -> SendCoinSheet(engine, coin, dismiss)
        view == CoinView.MOVE -> MoveCoinSheet(engine, listOf(coin), dismiss, moved = { dismiss() })
        else -> Sheet(sat(coin.value), dismiss = dismiss) {
            Column(Modifier.testTag("coin-sheet")) {
                val why = when (contract) {
                    is CoinContract.NotOffered -> notOffered(contract.why)
                    CoinContract.NoFit -> notOffered(NoOffer.NoFit)
                    else -> null
                }
                if (why != null) {
                    Text(
                        why,
                        modifier = Modifier.padding(horizontal = 4.dp).testTag("not-offered"),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    val hubs = ui.hubs.filter { it.contracts != null }
                    if (hubs.isNotEmpty()) {
                        Group("Protect at") {
                            hubs.forEachIndexed { i, hub ->
                                if (i > 0) Divider()
                                Entry(engine.called(hub.url), sub = SEE_VAULT, tag = "protect-at", onClick = {
                                    dismiss()
                                    go(hub.url)
                                })
                            }
                        }
                    }
                }
                Spacer(Modifier.height(16.dp))
                val open = contract is CoinContract.Open
                if (open) {
                    BigButton("Open a contract with it", Modifier.fillMaxWidth().testTag("offer-protect")) {
                        view = CoinView.OPEN
                    }
                    Spacer(Modifier.height(8.dp))
                }
                BigButton("Send onchain", Modifier.fillMaxWidth().testTag("coin-send"), quiet = open) {
                    view = CoinView.SEND
                }
                if (ui.balance.moving == 0uL) {
                    Spacer(Modifier.height(8.dp))
                    BigButton(MOVE_COIN_TITLE, Modifier.fillMaxWidth().testTag("move-in"), quiet = true) {
                        view = CoinView.MOVE
                    }
                }
            }
        }
    }
}
