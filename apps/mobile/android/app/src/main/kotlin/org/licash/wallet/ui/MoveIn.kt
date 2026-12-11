package org.licash.wallet.ui

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RadioButton
import androidx.compose.material3.TextButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import org.licash.core.Activity
import org.licash.core.ContractQuote
import org.licash.core.ContractState
import org.licash.core.DepositCoin
import org.licash.core.Holding
import org.licash.core.Hub
import org.licash.core.HubRoom
import org.licash.core.LicashException
import org.licash.core.NoOffer
import org.licash.core.contractRoom
import org.licash.core.SendableCoin
import org.licash.wallet.Engine
import org.licash.wallet.Ui
import org.licash.wallet.explain
import org.licash.wallet.sat

// Moving one coin on Bitcoin to Licash, in one chooser: the hub it goes to,
// then adding it to the balance there or opening a contract with it. One is
// recommended, from what the live contracts at that hub have room for. The
// view's move-in.tsx and move-in-logic.ts say the same.

internal const val MOVE_COIN_TITLE = "Move to Licash"

/** Said on the coin's own sheet, over its two actions. */
internal const val MOVE_COIN_SAYS = "Move it to Licash to use it there."
internal const val MOVE_COIN_NO_HUB = "No hub to move it to."
internal const val MOVE_COIN_CHOOSE = "Coin"
internal const val MOVE_HUB_CHOOSE = "Hub"
internal const val MOVE_COIN_TOO_SMALL = "This coin is too small to bring in here."
internal const val MOVE_HUB_TAKES_NONE = "This hub takes no coins now."

/** The two ways a coin moves: into the balance at a hub, or paying for a contract there. */
internal enum class MoveWay(val title: String, val says: String) {
    ADD("Add to balance", "Faster and cheaper"),
    OPEN("Open a contract", "Protects it as well"),
}

internal fun moveCoinLabel(coin: SendableCoin) = "Move ${sat(coin.value)}"

/** The coin moved when none is chosen: the largest (the first of equals). */
internal fun largestCoin(coins: List<SendableCoin>): SendableCoin? =
    coins.fold(null as SendableCoin?) { best, c -> if (best == null || c.value > best.value) c else best }

/**
 * The hubs a coin can move to: those that open contracts, as they were added. Of none
 * that do, all: a swap provider may take the deposit for a hub that does not, and the
 * core says if none does.
 */
internal fun moveHubs(hubs: List<Hub>): List<Hub> = hubs.filter { it.contracts != null }.ifEmpty { hubs }

/**
 * The hub a move is to start at, of `hubs` ([moveHubs]): the first whose live
 * contracts have room for the coin (`rooms`, by URL, of [HubCover.room]), else
 * the first. Null with none.
 */
internal fun defaultMoveHub(hubs: List<Hub>, rooms: Map<String, ULong>, coin: ULong): Hub? =
    hubs.firstOrNull { (rooms[it.url] ?: 0uL) >= coin } ?: hubs.firstOrNull()

/** The way recommended, and why in a line, if there are two to choose from. */
internal data class MoveAdvice(val way: MoveWay, val why: String?)

/**
 * What to recommend for a coin at a hub: adding it when the live contracts
 * there have room for it (`roomy`), else a contract of its own when the hub
 * opens one for it (`canOpen`) and it is not `costly` (more than half the
 * coin, as Home says, [notOffered]); with only adding left, nothing to say.
 * `live`: the contracts there are more than none, to word what lacks.
 */
internal fun moveAdvice(roomy: Boolean, canOpen: Boolean, live: Boolean, costly: Boolean): MoveAdvice = when {
    roomy -> MoveAdvice(MoveWay.ADD, "Your contract covers it")
    canOpen && costly -> MoveAdvice(MoveWay.ADD, notOffered(NoOffer.Costly))
    canOpen -> MoveAdvice(MoveWay.OPEN, if (live) "Your contracts would not cover it" else "No contract covers it yet")
    else -> MoveAdvice(MoveWay.ADD, null)
}

/** What a coin at a hub can be offered: both ways, either one, none, or not known yet ([moveOffer]). */
internal enum class MoveOffer { BOTH, ADD, OPEN, NONE, READING }

/**
 * What to offer: adding it (`addable`, as the quote of its cost says before the tap) and
 * opening a contract (`canOpen`). With neither, none once the contract's quote is read
 * (`settled`), else not known yet.
 */
internal fun moveOffer(addable: Boolean, canOpen: Boolean, settled: Boolean): MoveOffer = when {
    addable && canOpen -> MoveOffer.BOTH
    addable -> MoveOffer.ADD
    canOpen -> MoveOffer.OPEN
    settled -> MoveOffer.NONE
    else -> MoveOffer.READING
}

/**
 * Whether a contract at `hub` can be opened with `coin`: the hub opens
 * them and has room (its `room`, [noRoom]), and its quote takes this coin
 * whole ([fitting]). Not before the quote is read.
 */
internal fun canOpenWith(
    hub: Hub,
    room: HubRoom?,
    quote: ContractQuote?,
    coin: SendableCoin,
    fits: (ContractQuote) -> List<DepositCoin> = ::fitting,
): Boolean = noRoom(hub.contracts != null, room) == null && quote != null && fits(quote).any { it.outpoint == coin.coin }

/**
 * Moving a coin to Licash, in words and a choice first. One coin moves
 * whole: `coins` has her choose among several (the largest at first), else
 * the one is fixed. Adding it carries on without the sheet (the engine does
 * the move, [Engine.moveCoin]), so it may be left; it fails in words. Once
 * made, `moved` is told the move, to follow it. Opening a contract goes on
 * in the contract's own sheet, and once it is opened `toHub` (if given) shows
 * that hub's page, where it is set up. The view's move-in.tsx says the same.
 */
@Composable
internal fun MoveCoinSheet(
    engine: Engine,
    ui: Ui,
    coins: List<SendableCoin>,
    dismiss: () -> Unit,
    toHub: ((String) -> Unit)? = null,
    moved: (Activity) -> Unit,
) {
    val scope = rememberCoroutineScope()
    val feel = rememberFeel()
    var chosen by remember { mutableStateOf(largestCoin(coins)?.coin) }
    var hubUrl by remember { mutableStateOf<String?>(null) }
    var picked by remember { mutableStateOf<MoveWay?>(null) }
    var moving by remember { mutableStateOf(false) }
    var stage by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var unprotected by remember { mutableStateOf(false) }
    var fee by remember { mutableStateOf<ULong?>(null) }
    var addable by remember { mutableStateOf(true) }
    var holdings by remember { mutableStateOf<List<Holding>>(emptyList()) }
    var quote by remember { mutableStateOf<ContractQuote?>(null) }
    var opening by remember { mutableStateOf(false) }
    val wait = rememberWait(moving, failed = error != null)
    // A coin spent meanwhile is no longer there to be chosen: the largest left.
    // The coin is spent by its move: it stays shown, so the sheet is there to tell the move made.
    val current = coins.find { it.coin == chosen } ?: largestCoin(coins)
    val shown = remember { mutableStateOf(current) }
    if (current != null) shown.value = current
    val coin = shown.value ?: return
    val hubs = moveHubs(ui.hubs)
    LaunchedEffect(ui.balance, ui.contracts) { engine.holdings().onSuccess { holdings = it } }
    val rooms = hubs.associate { h -> h.url to hubCover(h.url, holdings.find { sameHub(it.hub, h.url) }, ui.contracts, emptyList()).room }
    val hub = hubs.find { it.url == hubUrl } ?: defaultMoveHub(hubs, rooms, coin.value)
    // Its contract quote, read for the hub shown: none is known to fit before.
    LaunchedEffect(hub?.url, hub?.contracts != null) {
        quote = null
        val h = hub
        if (h != null && h.contracts != null) engine.contractQuote(h.url).onSuccess { quote = it }
    }
    // What moving it costs, read for the coin and hub shown, before the tap.
    LaunchedEffect(coin.coin, hub?.url) {
        fee = null
        addable = true
        if (hub != null) engine.moveCoinFee(coin.coin, hub.url).onSuccess { fee = it; addable = it != null }
    }
    val asked = quote
    if (opening && asked != null) {
        // The contract's own flow, for this coin: only closed, never declined.
        OfferSheet(engine, asked, coin = coin.coin, toHub = toHub, dismiss = dismiss)
        return
    }
    val roomy = hub != null && (rooms[hub.url] ?: 0uL) >= coin.value
    val canOpen = hub != null && canOpenWith(hub, hub.contracts?.let(::contractRoom), quote, coin)
    val live = hub != null && ui.contracts.any { sameHub(it.hub, hub.url) && it.state == ContractState.Protecting }
    val advice = moveAdvice(roomy, canOpen, live, costly = quote?.costly?.contains(coin.coin) == true)
    val settled = hub == null || hub.contracts == null || quote != null
    val offer = moveOffer(addable, canOpen, settled)
    val way = when (offer) {
        MoveOffer.OPEN -> MoveWay.OPEN
        MoveOffer.BOTH -> picked ?: advice.way
        else -> MoveWay.ADD
    }
    Sheet(MOVE_COIN_TITLE, dismiss = dismiss) {
        Column(Modifier.testTag("move-coin")) {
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
            coinWarning(coin, anyNoReserve(ui.contracts))?.let { Column(Modifier.testTag("move-coin-fee-coin")) { Say(it) } }
            if (hubs.size > 1) {
                Text(MOVE_HUB_CHOOSE, modifier = Modifier.padding(top = 8.dp), style = MaterialTheme.typography.bodyLarge)
                Row(Modifier.horizontalScroll(rememberScrollState())) {
                    for (h in hubs) {
                        FilterChip(
                            selected = h.url == hub?.url,
                            onClick = { hubUrl = h.url; picked = null },
                            enabled = !moving,
                            label = { Text(engine.called(h.url)) },
                            modifier = Modifier.padding(end = 8.dp).testTag("move-hub-choice"),
                        )
                    }
                }
            } else if (hub != null) {
                Say("At ${engine.called(hub.url)}")
            }
            // Two to choose from once a contract can be opened with it and adding is possible: else the one there is.
            if (offer == MoveOffer.BOTH) {
                for (option in MoveWay.entries) {
                    val recommended = option == advice.way && advice.why != null
                    WayRow(
                        option,
                        selected = option == way,
                        sub = if (recommended) advice.why!! else option.says,
                        recommended = recommended,
                        enabled = !moving,
                    ) { picked = option }
                }
            }
            fee?.takeIf { way == MoveWay.ADD }?.let { Column(Modifier.testTag("move-coin-fee")) { Say("Fee ${sat(it)}") } }
            if (offer == MoveOffer.NONE) Say(if (hub?.contracts != null) MOVE_COIN_TOO_SMALL else MOVE_HUB_TAKES_NONE)
            error?.let { Problem(it) }
            if (unprotected && canOpen) {
                TextButton(onClick = { opening = true }, modifier = Modifier.testTag("move-open-instead")) { Text("Open a contract with it") }
            }
            Spacer(Modifier.height(12.dp))
            if (offer != MoveOffer.NONE) BigButton(
                if (way == MoveWay.OPEN) "Continue" else moveCoinLabel(coin),
                Modifier.fillMaxWidth().testTag("move-in-anyway"),
                enabled = hub != null && offer != MoveOffer.READING,
                busy = moving,
            ) {
                if (way == MoveWay.OPEN) {
                    opening = true
                    return@BigButton
                }
                moving = true
                error = null
                unprotected = false
                stage = null
                scope.launch {
                    engine.moveCoin(coin.coin, hub?.url) { stage = it }
                        .onSuccess {
                            feel.confirm()
                            moved(it)
                        }
                        .onFailure {
                            unprotected = it is LicashException.Unprotected
                            error = explain(it)
                            feel.reject()
                        }
                    moving = false
                }
            }
            Waited(wait, Modifier.padding(top = 12.dp), stage = stage, leave = true)
        }
    }
}

/** One way of moving, to select: its title, a line under it, "Recommended" if it is. */
@Composable
private fun WayRow(way: MoveWay, selected: Boolean, sub: String, recommended: Boolean, enabled: Boolean, pick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().selectable(selected, enabled = enabled, role = Role.RadioButton, onClick = pick)
            .padding(vertical = 4.dp).testTag("move-way-${way.name.lowercase()}"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        RadioButton(selected, onClick = null, enabled = enabled)
        Column(Modifier.weight(1f).padding(start = 12.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(way.title, style = MaterialTheme.typography.bodyLarge)
                if (recommended) {
                    Text(
                        "Recommended",
                        modifier = Modifier.padding(start = 8.dp),
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.primary,
                    )
                }
            }
            Text(sub, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}
