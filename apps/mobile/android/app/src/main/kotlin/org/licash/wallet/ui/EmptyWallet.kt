package org.licash.wallet.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import org.licash.core.Activity
import org.licash.core.BearerItem
import org.licash.core.BearerStatus
import org.licash.core.Bridge
import org.licash.core.Holding
import org.licash.core.Kind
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
        var error by remember { mutableStateOf<String?>(null) }
        LaunchedEffect(ui.balance, ui.history, ui.hubs) {
            error = null
            engine.bridges().onSuccess { bridges = it }.onFailure { error = explain(it) }
            engine.bearers().onSuccess { items -> notes = items.filter { it.state == BearerStatus.WAITING } }
                .onFailure { error = explain(it) }
            engine.holdings().onSuccess { holdings = it }.onFailure { error = explain(it) }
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
        Group("Onchain") {
            if (hasVault(ui.contracts)) Say("Keep enough bitcoin for recovery fees until your contracts are closed.")
            Entry("Review coins", value = sat(ui.balance.onchain), sub = "Send one whole coin at a time", tag = "empty-coins") {
                money(ON_BITCOIN)
            }
        }
    }
}
