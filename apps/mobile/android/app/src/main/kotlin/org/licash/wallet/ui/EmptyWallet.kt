package org.licash.wallet.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import org.licash.core.Activity
import org.licash.core.BearerItem
import org.licash.core.BearerStatus
import org.licash.core.Bridge
import org.licash.core.Dust
import org.licash.core.DustPlace
import org.licash.core.Holding
import org.licash.core.Kind
import org.licash.core.LicashException
import org.licash.core.State
import org.licash.wallet.Engine
import org.licash.wallet.Ui
import org.licash.wallet.explain
import org.licash.wallet.msat
import org.licash.wallet.sat

@Composable
internal fun EmptyWallet(
    engine: Engine,
    ui: Ui,
    money: (String) -> Unit,
    send: () -> Unit,
    bearer: (String) -> Unit,
    activity: (Activity) -> Unit,
    back: () -> Unit,
) {
    var account by remember { mutableStateOf<Bridge?>(null) }
    val close = { account = null }
    BackHandler(enabled = account != null, onBack = close)
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp)) {
        val selected = account
        if (selected != null) {
            TopBar("Connected apps", close)
            BridgesPage(engine, selected) { account = it }
            return@Column
        }
        TopBar("Empty wallet", back)
        Say("Each transfer needs your approval. Cold storage stays separate.")
        var bridges by remember { mutableStateOf<List<Bridge>>(emptyList()) }
        var notes by remember { mutableStateOf<List<BearerItem>>(emptyList()) }
        var holdings by remember { mutableStateOf<List<Holding>>(emptyList()) }
        var dust by remember { mutableStateOf<List<Dust>>(emptyList()) }
        var donating by remember { mutableStateOf<Dust?>(null) }
        var reloads by remember { mutableStateOf(0) }
        var error by remember { mutableStateOf<String?>(null) }
        LaunchedEffect(ui.balance, ui.history, ui.hubs, reloads) {
            error = null
            engine.bridges().onSuccess { bridges = it }.onFailure { error = explain(it) }
            engine.bearers().onSuccess { items -> notes = items.filter { it.state == BearerStatus.WAITING } }
                .onFailure { error = explain(it) }
            engine.holdings().onSuccess { holdings = it }.onFailure { error = explain(it) }
            engine.dust().onSuccess { dust = it }.onFailure { error = explain(it) }
        }
        error?.let { Problem("Couldn't check all funds. $it") }
        val pending = ui.history.filter { it.state == State.PENDING && it.kind != Kind.BEARER }
        if (pending.isNotEmpty() || ui.incoming.isNotEmpty()) {
            Group("Under way") {
                (ui.incoming + pending).distinctBy { it.kind to it.id }.forEach { item ->
                    Entry("Review payment", value = msat(item.amountMsat), onClick = { activity(item) })
                }
            }
        }
        if (bridges.isNotEmpty()) Group("Connected apps") {
            bridges.forEach { bridge ->
                Entry(bridgeName(bridge), sub = "Check balance, withdrawals and automatic top-ups", onClick = { account = bridge })
            }
        }
        if (notes.isNotEmpty()) Group("Bearer notes") {
            Say("Only take back a note you haven't given away.")
            notes.forEach { item ->
                Entry("Check note", value = msat(item.amountMsat), sub = engine.called(item.hub), onClick = { bearer(item.id) })
            }
        }
        Group("Licash") {
            val balance = ui.balance
            Entry("Available", value = msat(balance.notesMsat), tag = "empty-available", onClick = send.takeIf { balance.notesMsat > 0uL })
            if (balance.notesPendingMsat > 0uL) Line("Pending", msat(balance.notesPendingMsat))
            val hubs = holdings.map { it.hub } + ui.contracts.filter { hasVault(listOf(it)) }.map { it.hub }
            hubs.distinctBy { it.trimEnd('/') }.forEach { hub ->
                val held = holdings.find { sameHub(it.hub, hub) }?.availableMsat
                val live = hasVault(ui.contracts.filter { sameHub(it.hub, hub) })
                if (live || (held ?: 0uL) > 0uL) {
                    Entry(
                        engine.called(hub),
                        value = held?.let { msat(it) },
                        sub = if (live) "Review contract and cash out options" else "Review cash out options",
                        onClick = { money(hub) },
                    )
                }
            }
            if (balance.reserved > 0uL) Line("In reserve", sat(balance.reserved))
            if (balance.moving + balance.opening > 0uL) Line("Being added", sat(balance.moving + balance.opening))
        }
        if (dust.isNotEmpty()) Group("Dust") {
            Say(DUST_MEANS)
            dust.forEach { item ->
                Entry(
                    dustName(engine, item),
                    value = msat(item.amountMsat),
                    sub = "Too little to send. Donate it to this ${dustRole(item.place)}.",
                    tag = "empty-dust",
                    onClick = { donating = item },
                )
            }
        }
        Group("Onchain") {
            if (hasVault(ui.contracts)) Say("Keep enough bitcoin for recovery fees until your contracts are closed.")
            Entry("Review coins", value = sat(ui.balance.onchain), sub = "Send one whole coin at a time", tag = "empty-coins") {
                money(ON_BITCOIN)
            }
        }
        donating?.let { item ->
            DonateDust(engine, item, dustName(engine, item), reload = { reloads++ }, dismiss = { donating = null })
        }
    }
}

internal const val DUST_MEANS =
    "Too little to send or withdraw at all. You may give it to whoever holds it, so that nothing is left. " +
        "Nothing is donated unless you confirm it."

/** Who holds dust, in a word: the hub, or the operator of the bridge. */
internal fun dustRole(place: DustPlace): String = when (place) {
    DustPlace.HUB -> "hub"
    DustPlace.BRIDGE -> "bridge operator"
}

/** What dust is called to its owner: a hub as everywhere else, a bridge by the name it has. */
private fun dustName(engine: Engine, dust: Dust): String = when (dust.place) {
    DustPlace.HUB -> engine.called(dust.url)
    DustPlace.BRIDGE -> dust.name
}

/** Whether `e` refuses a donation because the balance is no longer what was shown. */
internal fun dustChanged(e: Throwable): Boolean {
    val reason = when (e) {
        is LicashException.Invalid -> e.reason
        is LicashException.Failed -> e.reason
        is LicashException.Unavailable -> e.reason
        else -> e.message
    }
    return reason?.contains("not the dust", ignoreCase = true) == true
}

internal const val DUST_CHANGED = "The balance there changed, so nothing was donated. The list is up to date again."

internal const val DUST_UNANSWERED =
    "The bridge didn't answer. The donation is pending in Activity and is asked again later."

/** What is told once a donation was made. */
internal fun dustDonated(dust: Dust, to: String): String = "Donated ${msat(dust.amountMsat)} to $to. It is in Activity."

/** What is told of a donation that failed: none if [explain] says it best. */
internal fun dustFailed(dust: Dust, e: Throwable): String? = when {
    dustChanged(e) -> DUST_CHANGED
    dust.place == DustPlace.BRIDGE && e is LicashException.Unavailable -> DUST_UNANSWERED
    else -> null
}

/**
 * The question before a donation: who gets exactly how much, that it costs
 * nothing and leaves nothing, and that it can't be undone. Only "Donate"
 * gives anything.
 */
@Composable
private fun DonateDust(engine: Engine, dust: Dust, to: String, reload: () -> Unit, dismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var said by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    Sheet("Donate dust", dismiss = dismiss, dismissable = !busy) {
        Line("To", "$to, the ${dustRole(dust.place)}", tag = "dust-to")
        Line("Amount", msat(dust.amountMsat), tag = "dust-amount")
        Line("Fee", "0 sat", tag = "dust-fee")
        Line("Left there", "0 sat", tag = "dust-left")
        Say("This can't be undone.")
        when (val done = said) {
            null -> BigButton("Donate", Modifier.fillMaxWidth().testTag("dust-donate"), danger = true, enabled = !busy, busy = busy) {
                busy = true
                error = null
                scope.launch {
                    engine.donateDust(dust.place, dust.url, dust.amountMsat)
                        .onSuccess { said = dustDonated(dust, to); reload() }
                        .onFailure {
                            error = dustFailed(dust, it) ?: explain(it)
                            reload()
                        }
                    busy = false
                }
            }
            else -> {
                Text(done, Modifier.testTag("dust-donated"), style = MaterialTheme.typography.bodyLarge)
                TextButton(onClick = dismiss) { Text("Done") }
            }
        }
        error?.let {
            Problem(it)
            TextButton(onClick = dismiss) { Text("Close") }
        }
    }
}
