package org.licash.wallet.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import org.licash.core.AppTerms
import org.licash.core.Bridge
import org.licash.core.BridgeAccount
import org.licash.core.BridgeApp
import org.licash.core.BudgetPeriod
import org.licash.core.ConnectedApp
import org.licash.core.ImportSource
import org.licash.core.ImportedNotes
import org.licash.core.LicashException
import org.licash.core.State
import org.licash.core.TopUpRules
import org.licash.wallet.Engine
import org.licash.wallet.HUB_UNREACHABLE
import org.licash.wallet.explain
import org.licash.wallet.host
import org.licash.wallet.hubTrouble
import org.licash.wallet.msat
import org.licash.wallet.msatDigits
import org.licash.wallet.msatOf

internal const val BRIDGES_MEANS =
    "Use Licash in other apps. A bridge holds the money they use, and rests on its operator's word: keep little there."

internal const val BRIDGE_CHOSEN =
    "The wallet picks one at a hub you use when it can, else the cheapest, and keeps it. " +
        "After a restore it looks for your earlier account first."

private const val EXPORT_MEANS =
    "Freezes the bridge for good: it pays nothing out from then on, until its operator unfreezes it. " +
        "Its notes come to this phone, for a recovery of your contract with its hub to claim " +
        "should the hub stop cooperating, within what your own notes leave of the contract's cap."

/** What an app that pays may spend each week unless its owner says otherwise, in sat. */
internal const val DEFAULT_APP_BUDGET_SAT = "10000"

/** The budget periods an app's budget starts again after, as chosen (the week by default). */
internal val PERIODS = listOf(
    BudgetPeriod.DAILY to "Day",
    BudgetPeriod.WEEKLY to "Week",
    BudgetPeriod.MONTHLY to "Month",
    BudgetPeriod.NEVER to "Ever",
)

/** A bridge's name: as it says, else its host. */
internal fun bridgeName(bridge: Bridge): String = bridge.name?.takeIf { it.isNotBlank() } ?: name(bridge.url)

/**
 * The top-up rules typed, in sat with up to three decimals: below `below`,
 * up to `upTo`, `daily` at most a day, each fee at most `maxFee` if typed.
 * None if they make no sense.
 */
internal fun rulesOf(below: String, upTo: String, daily: String, maxFee: String): TopUpRules? {
    val b = msatOf(below) ?: return null
    val u = msatOf(upTo) ?: return null
    val d = msatOf(daily) ?: return null
    val fee = if (maxFee.isBlank()) null else msatOf(maxFee) ?: return null
    if (u == 0uL || b > u || d == 0uL) return null
    return TopUpRules(b, u, d, fee)
}

/** What top-up rules do, in words. */
internal fun rulesWords(rules: TopUpRules?): String = when (rules) {
    null -> "Topped up by hand"
    else -> "Below ${msat(rules.belowMsat)}, up to ${msat(rules.upToMsat)}, ${msat(rules.dailyMsat)} a day at most"
}

internal const val ZAP_KEY_MEANS =
    "Zaps to your Lightning Address are receipted on Nostr for this key, your profile's npub. Without one, it takes no zaps."

/** A zap key, an npub, in a line. */
internal fun zapKeyWords(key: String?): String = when {
    key.isNullOrEmpty() -> "None"
    key.length > 20 -> "${key.take(12)}…${key.takeLast(6)}"
    else -> key
}

/** What an app may do and has spent, in words. */
internal fun appWords(app: BridgeApp): String {
    if (app.revoked) return "Revoked"
    val may = when {
        app.pay && app.receive -> "Pays and is paid"
        app.pay -> "Pays"
        else -> "Is paid"
    }
    val budget = app.budgetMsat?.let { b ->
        val per = when (app.period) {
            BudgetPeriod.DAILY -> " a day"
            BudgetPeriod.WEEKLY -> " a week"
            BudgetPeriod.MONTHLY -> " a month"
            BudgetPeriod.YEARLY -> " a year"
            else -> ""
        }
        "${msat(app.spentMsat)} of ${msat(b)}$per"
    }
    return listOfNotNull(may, budget).joinToString(", ")
}

/** Notes imported, in words. */
internal fun importedWords(imported: ImportedNotes): String {
    val said = "${imported.added} notes worth ${msat(imported.amountMsat)} imported"
    val locks = if (imported.locks > 0u) {
        ", and ${imported.locks} stuck payments worth ${msat(imported.lockedMsat)}, claimable once expired"
    } else {
        ""
    }
    val known = if (imported.known > 0u) ", ${imported.known} imported before" else ""
    val unknown = if (imported.unknown > 0u) ", ${imported.unknown} of a hub you don't use left out" else ""
    return said + locks + known + unknown
}

/**
 * Connected apps: the bridges added, each opening its account (`open`,
 * held by Settings, whose Back closes it); one found on Nostr, or added by
 * its address and pairing code; and the notes imported of frozen ones.
 */
@Composable
internal fun BridgesPage(engine: Engine, open: Bridge?, opened: (Bridge?) -> Unit) {
    var bridges by remember { mutableStateOf<List<Bridge>?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    // Read again each time the list shows: a bridge added, named or removed since.
    LaunchedEffect(open == null) {
        if (open != null) return@LaunchedEffect
        engine.bridges().onSuccess { bridges = it; error = null }.onFailure { error = explain(it) }
    }
    open?.let { bridge ->
        BridgePage(engine, bridge) { opened(null) }
        return
    }
    Say(BRIDGES_MEANS)
    bridges?.takeIf { it.isNotEmpty() }?.let { list ->
        Group("") {
            list.forEachIndexed { i, bridge ->
                if (i > 0) Divider()
                Entry(bridgeName(bridge), Modifier.testTag("bridge"), sub = rulesWords(bridge.rules), onClick = { opened(bridge) })
            }
        }
    }
    error?.let { Problem(it) }
    if (bridges?.isEmpty() == true) Group("Lightning account") { GetAccount(engine, opened) }
    Group("Use a specific bridge") { AddBridge(engine, opened) }
    Group("Imported from a bridge") { ImportedPage(engine) }
}

/**
 * The wallet's own choice of a bridge, kept: the one it has already, else the
 * one it holds an account at (after a restore), else a cheap one at a hub
 * used. Offered while there is none; the sheet says what a bridge is first,
 * and the bridge's page opens once it is chosen.
 */
@Composable
private fun GetAccount(engine: Engine, added: (Bridge) -> Unit) {
    val scope = rememberCoroutineScope()
    var asking by remember { mutableStateOf(false) }
    var choosing by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val feel = rememberFeel()
    TextButton(onClick = { asking = true }, modifier = Modifier.testTag("adopt-bridge")) {
        Text("Get a Lightning account")
    }
    if (asking) {
        Sheet("Get a Lightning account", dismiss = { asking = false; error = null }, dismissable = !choosing) {
            Say(BRIDGES_MEANS)
            Say(BRIDGE_CHOSEN)
            BigButton(
                if (choosing) "Choosing…" else "Choose a bridge for me",
                Modifier.fillMaxWidth().testTag("adopt-bridge-confirm"),
                busy = choosing,
            ) {
                choosing = true
                error = null
                scope.launch {
                    engine.adoptBridge()
                        .onSuccess { asking = false; feel.confirm(); added(it) }
                        .onFailure { error = explain(it); feel.reject() }
                    choosing = false
                }
            }
            Waited(rememberWait(choosing, failed = error != null))
            error?.let { Problem(it) }
        }
    }
}

/** A bridge added by its address, and its operator's pairing code if it keeps only its owner's. */
@Composable
private fun AddBridge(engine: Engine, added: (Bridge) -> Unit) {
    val scope = rememberCoroutineScope()
    var url by remember { mutableStateOf("") }
    var pairing by remember { mutableStateOf("") }
    var allowHttp by remember { mutableStateOf(false) }
    var adding by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val feel = rememberFeel()
    Field(url, "Bridge address", "bridge-url", KeyboardType.Uri) { url = it }
    Field(pairing, "Pairing code, if it asks one", "bridge-pairing") { pairing = it }
    // Plain HTTP: anyone on the way could answer in the bridge's stead.
    if (url.trim().startsWith("http://", ignoreCase = true)) {
        Toggle(
            "Allow plain HTTP",
            allowHttp,
            sub = "Anyone on the way could answer for it: for tests, never real money",
        ) { allowHttp = it }
    }
    FilledTonalButton(
        enabled = url.isNotBlank() && !adding,
        onClick = {
            adding = true
            scope.launch {
                engine.addBridge(url.trim(), pairing.trim().ifEmpty { null }, allowHttp)
                    .onSuccess { url = ""; pairing = ""; error = null; feel.confirm(); added(it) }
                    .onFailure { error = explain(it); feel.reject() }
                adding = false
            }
        },
        modifier = Modifier.padding(vertical = 8.dp).testTag("add-bridge"),
    ) { Text(if (adding) "…" else "Add") }
    Waited(rememberWait(adding, failed = error != null))
    error?.let { Problem(it) }
}

/** A bridge: its account, topping it up, its rules, apps and address; exporting its notes, or forgetting it. */
@Composable
private fun BridgePage(engine: Engine, start: Bridge, gone: () -> Unit) {
    val scope = rememberCoroutineScope()
    var bridge by remember { mutableStateOf(start) }
    var account by remember { mutableStateOf<BridgeAccount?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var naming by remember { mutableStateOf(false) }
    var zapping by remember { mutableStateOf(false) }
    var connecting by remember { mutableStateOf(false) }
    var revoking by remember { mutableStateOf<BridgeApp?>(null) }
    var exporting by remember { mutableStateOf(false) }
    var removing by remember { mutableStateOf(false) }
    val url = bridge.url
    fun reload() {
        scope.launch {
            engine.bridgeAccount(url).onSuccess { account = it; error = null }.onFailure { error = explain(it) }
        }
    }
    LaunchedEffect(url) { reload() }
    Text(bridgeName(bridge), Modifier.padding(top = 8.dp), style = MaterialTheme.typography.titleMedium)
    Text(
        url,
        style = MaterialTheme.typography.bodySmall,
        fontFamily = FontFamily.Monospace,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
    Group("Account") {
        Line("Balance", account?.let { msat(it.balanceMsat) } ?: "…", tag = "bridge-balance")
        account?.takeIf { it.reservedMsat > 0uL }?.let { Line("Held for payments", msat(it.reservedMsat)) }
        if (bridge.addresses) {
            Line(
                "Lightning Address",
                account?.lightningAddress ?: "None",
                tag = "bridge-address",
                onClick = { naming = true },
            )
            Line(
                "Zap key",
                zapKeyWords(account?.zapKey),
                tag = "bridge-zap-key",
                onClick = { zapping = true },
            )
        }
    }
    error?.let { Problem(it) }
    Group("Move") { BridgeMoves(engine, bridge, account?.balanceMsat, account?.withdrawableMsat) { reload() } }
    Group("Automatic top-ups") {
        RulesEditor(bridge.rules) { rules ->
            engine.setBridgeRules(url, rules).onSuccess { bridge = bridge.copy(rules = rules) }
        }
    }
    Group("Apps") {
        account?.apps?.filter { !it.revoked }?.forEach { app ->
            Entry(app.name, Modifier.testTag("bridge-app"), sub = appWords(app), onClick = { revoking = app })
            Divider()
        }
        TextButton(onClick = { connecting = true }, modifier = Modifier.testTag("connect-app")) { Text("Connect an app") }
    }
    // An open bridge's notes are every account's: only its operator exports them.
    if (!bridge.open) {
        Group("") {
            Entry("Freeze and export its notes", tag = "export-bridge", color = MaterialTheme.colorScheme.error) {
                exporting = true
            }
        }
    }
    Group("") {
        Entry("Remove bridge", tag = "remove-bridge", color = MaterialTheme.colorScheme.error) { removing = true }
    }
    if (naming) NameAddress(engine, url, account?.lightningAddress) { named ->
        naming = false
        named?.let { account = it }
    }
    if (zapping) ZapKey(engine, url, account?.zapKey) { set ->
        zapping = false
        set?.let { account = it }
    }
    if (connecting) ConnectApp(engine, url) { connecting = false; reload() }
    revoking?.let { app ->
        Confirm(app.name, appWords(app), "Revoke", dismiss = { revoking = null }) {
            engine.revokeApp(url, app.key).map { "Revoked" }.also { reload() }
        }
    }
    if (exporting) {
        Confirm("Freeze and export", EXPORT_MEANS, "Freeze and export", dismiss = { exporting = false; reload() }) {
            engine.exportBridge(url).map { importedWords(it.imported) }
        }
    }
    if (removing) {
        Confirm(
            "Remove bridge",
            "Forgets the bridge here. Its account stays there, found again by adding it.",
            "Remove",
            dismiss = { removing = false },
        ) {
            engine.removeBridge(url).map { "Removed" }.also { r -> if (r.isSuccess) gone() }
        }
    }
}

/** The two ways money goes between the wallet's notes and a bridge account. */
internal enum class Move(val title: String, val tag: String) {
    TOP_UP("Top up", "bridge-top-up"),
    WITHDRAW("Withdraw", "bridge-withdraw"),
}

/** What a move does, in words: where the money comes from and goes, and what else it costs. */
internal fun moveMeans(move: Move, hub: String, balanceMsat: ULong?): String {
    val at = host(hub)
    return when (move) {
        Move.TOP_UP ->
            "Paid from your notes at $at, the hub of this bridge, with its fee on top. " +
                "Money you hold at another hub is not used: move it to $at first."
        Move.WITHDRAW ->
            (balanceMsat?.let { "The account holds ${msat(it)}. " } ?: "") +
                "Paid back into your notes at $at. The hub's fee comes out of the account too, " +
                "so it must hold the amount and a little more."
    }
}

/** Said of a bridge that could not reach the hub, or could not be reached, mid-move: the move may have gone through. */
internal fun moveUnreachable(hub: String): String =
    "Couldn't reach the bridge or its hub, ${host(hub)}. Check the balance before you try again: the move may have gone through."

private val HUB_HOLDS_TOO_LITTLE = Regex("holds that much there, its fee on top", RegexOption.IGNORE_CASE)
private val ACCOUNT_HOLDS_TOO_LITTLE = Regex("insufficient balance", RegexOption.IGNORE_CASE)

/**
 * Why a move failed, in words that tell too little money at the bridge's
 * hub (or in the account) from a hub or bridge not reached: what the error
 * says is all the evidence, nothing here asks the hub again.
 */
internal fun moveFailure(move: Move, e: Throwable, hub: String): String {
    val at = host(hub)
    val reason = when (e) {
        is LicashException.Invalid -> e.reason
        is LicashException.Unavailable -> e.reason
        is LicashException.Failed -> e.reason
        else -> null
    }
    return when {
        move == Move.TOP_UP && e is LicashException.Insufficient ->
            "Not enough at $at: ${msat(e.neededMsat)} needed with the fee, ${msat(e.availableMsat)} there. " +
                "Money you hold at another hub is not used here: move it to $at, or try less."
        move == Move.TOP_UP && reason != null && HUB_HOLDS_TOO_LITTLE.containsMatchIn(reason) ->
            "You don't hold that much at $at with the fee on top. " +
                "Money you hold at another hub is not used here: move it to $at, or try less."
        move == Move.WITHDRAW && reason != null && ACCOUNT_HOLDS_TOO_LITTLE.containsMatchIn(reason) ->
            "The account holds too little for this and the hub's fee. Try a little less."
        e is LicashException.Unavailable || (reason != null && hubTrouble(reason) == HUB_UNREACHABLE) ->
            moveUnreachable(hub)
        else -> explain(e)
    }
}

/** Where a withdrawal stands, said; one the bridge could not pay is a failure. */
internal fun withdrawSaid(state: State): Result<String> = when (state) {
    State.DONE -> Result.success("Withdrawn")
    State.PENDING -> Result.success("Withdrawing")
    State.FAILED -> Result.failure(LicashException.Failed("The bridge could not pay it. Check its balance, then try again."))
}

/**
 * Top up and withdraw, two rows each opening a sheet of its own, where the
 * amount is typed and whatever goes wrong is said in that sheet.
 * `balanceMsat` is the account's, if known, and `withdrawableMsat` the most a
 * withdrawal can take now, if the bridge says, which "Withdraw all" fills in
 * exactly; `moved` is called once a move
 * is tried, whatever came of it, for the account to be read again.
 */
@Composable
internal fun BridgeMoves(engine: Engine, bridge: Bridge, balanceMsat: ULong?, withdrawableMsat: ULong?, moved: () -> Unit) {
    var open by remember { mutableStateOf<Move?>(null) }
    Entry(Move.TOP_UP.title, tag = Move.TOP_UP.tag, onClick = { open = Move.TOP_UP })
    Divider()
    Entry(Move.WITHDRAW.title, tag = Move.WITHDRAW.tag, onClick = { open = Move.WITHDRAW })
    open?.let { move ->
        MoveSheet(engine, move, bridge, balanceMsat, withdrawableMsat, dismiss = { open = null }, moved = moved)
    }
}

/** An amount typed, in sat with up to three decimals, and `move` made with it in msat. */
@Composable
private fun MoveSheet(
    engine: Engine,
    move: Move,
    bridge: Bridge,
    balanceMsat: ULong?,
    withdrawableMsat: ULong?,
    dismiss: () -> Unit,
    moved: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var typed by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var said by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    val feel = rememberFeel()
    val amount = msatOf(typed)?.takeIf { it > 0uL }
    Sheet(move.title, dismiss = dismiss, dismissable = !busy) {
        Say(moveMeans(move, bridge.hub, balanceMsat))
        OutlinedTextField(
            value = typed,
            onValueChange = { typed = it },
            modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp).testTag("${move.tag}-amount"),
            singleLine = true,
            enabled = !busy,
            label = { Text("Amount, sat") },
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal, imeAction = ImeAction.Done),
            shape = RoundedCornerShape(14.dp),
        )
        withdrawableMsat?.takeIf { move == Move.WITHDRAW && it > 0uL }?.let { all ->
            TextButton(
                onClick = { typed = msatDigits(all).replace(",", "") },
                enabled = !busy,
                modifier = Modifier.testTag("${move.tag}-all"),
            ) { Text("Withdraw all, ${msat(all)}") }
        }
        BigButton(
            move.title,
            Modifier.fillMaxWidth().padding(top = 8.dp).testTag("${move.tag}-confirm"),
            enabled = amount != null,
            busy = busy,
        ) {
            val asked = amount ?: return@BigButton
            busy = true
            said = null
            error = null
            scope.launch {
                val done = when (move) {
                    Move.TOP_UP -> engine.topUpBridge(bridge.url, asked, null).map { "Topped up: ${msat(it.creditsMsat)}" }
                    Move.WITHDRAW -> engine.withdrawBridge(bridge.url, asked).fold({ withdrawSaid(it) }, { Result.failure<String>(it) })
                }
                done.onSuccess { said = it; typed = ""; feel.confirm() }
                    .onFailure { error = moveFailure(move, it, bridge.hub); feel.reject() }
                busy = false
                moved()
            }
        }
        Waited(rememberWait(busy, failed = error != null))
        said?.let { Text(it, Modifier.testTag("${move.tag}-said"), style = MaterialTheme.typography.bodyLarge) }
        error?.let { Problem(it) }
    }
}

/** The rules topping a bridge up each round, typed; saved, or turned off. */
@Composable
private fun RulesEditor(rules: TopUpRules?, save: suspend (TopUpRules?) -> Result<Unit>) {
    val scope = rememberCoroutineScope()
    var below by remember(rules) { mutableStateOf(rules?.belowMsat?.let(::msatDigits).orEmpty()) }
    var upTo by remember(rules) { mutableStateOf(rules?.upToMsat?.let(::msatDigits).orEmpty()) }
    var daily by remember(rules) { mutableStateOf(rules?.dailyMsat?.let(::msatDigits).orEmpty()) }
    var maxFee by remember(rules) { mutableStateOf(rules?.maxFeeMsat?.let(::msatDigits).orEmpty()) }
    var error by remember { mutableStateOf<String?>(null) }
    val typed = rulesOf(below, upTo, daily, maxFee)
    Text(rulesWords(rules), Modifier.padding(vertical = 8.dp).testTag("bridge-rules"), style = MaterialTheme.typography.bodyMedium)
    Field(below, "Below, sat", "rules-below", KeyboardType.Decimal) { below = it }
    Field(upTo, "Up to, sat", "rules-up-to", KeyboardType.Decimal) { upTo = it }
    Field(daily, "A day at most, sat", "rules-daily", KeyboardType.Decimal) { daily = it }
    Field(maxFee, "Fee at most, sat (optional)", "rules-max-fee", KeyboardType.Decimal) { maxFee = it }
    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        FilledTonalButton(
            enabled = typed != null && typed != rules,
            onClick = { scope.launch { save(typed).onSuccess { error = null }.onFailure { error = explain(it) } } },
            modifier = Modifier.testTag("save-rules"),
        ) { Text("Save") }
        if (rules != null) {
            TextButton(
                onClick = { scope.launch { save(null).onSuccess { error = null }.onFailure { error = explain(it) } } },
                modifier = Modifier.testTag("rules-off"),
            ) { Text("Turn off") }
        }
    }
    error?.let { Problem(it) }
}

/** The account's Lightning Address named, or cleared: the account as it then is, or none if left. */
@Composable
private fun NameAddress(engine: Engine, url: String, address: String?, done: (BridgeAccount?) -> Unit) {
    val scope = rememberCoroutineScope()
    var typed by remember { mutableStateOf(address?.substringBefore('@').orEmpty()) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    fun name(to: String?) {
        busy = true
        scope.launch {
            engine.nameBridgeAddress(url, to).onSuccess { done(it) }.onFailure { error = explain(it) }
            busy = false
        }
    }
    Sheet("Lightning Address", dismiss = { done(null) }, dismissable = !busy) {
        Say("Any Lightning wallet pays it, again and again, into this account, and zaps are receipted on Nostr.")
        Field(typed, "Name", "address-name") { typed = it }
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            FilledTonalButton(enabled = typed.isNotBlank() && !busy, onClick = { name(typed.trim()) }, modifier = Modifier.testTag("save-address")) {
                Text("Save")
            }
            if (address != null) {
                TextButton(enabled = !busy, onClick = { name(null) }) { Text("Clear") }
            }
        }
        Waited(rememberWait(busy, failed = error != null))
        error?.let { Problem(it) }
    }
}

/** The Nostr key the account's zaps are for, set or cleared: the account as it then is, or none if left. A key refused leaves the one set as it was. */
@Composable
private fun ZapKey(engine: Engine, url: String, key: String?, done: (BridgeAccount?) -> Unit) {
    val scope = rememberCoroutineScope()
    var typed by remember { mutableStateOf(key.orEmpty()) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    fun set(to: String?) {
        busy = true
        scope.launch {
            engine.setBridgeZapKey(url, to).onSuccess { done(it) }.onFailure { error = explain(it) }
            busy = false
        }
    }
    Sheet("Zap key", dismiss = { done(null) }, dismissable = !busy) {
        Say(ZAP_KEY_MEANS)
        Field(typed, "Nostr public key (npub)", "zap-key") { typed = it }
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            FilledTonalButton(enabled = typed.isNotBlank() && !busy, onClick = { set(typed.trim()) }, modifier = Modifier.testTag("save-zap-key")) {
                Text("Save")
            }
            if (key != null) {
                TextButton(enabled = !busy, onClick = { set(null) }, modifier = Modifier.testTag("clear-zap-key")) { Text("Clear") }
            }
        }
        Waited(rememberWait(busy, failed = error != null))
        error?.let { Problem(it) }
    }
}

/** Said once an app's connection is copied: who else may read it, and for how long. */
internal const val URI_COPIED = "Copied for a minute: other apps can read the clipboard meanwhile, " +
    "and whoever has it pays from this account. Paste it into the app now."

/** An app connected on the terms chosen: its URI shown once, to copy or scan into it. */
@Composable
private fun ConnectApp(engine: Engine, url: String, done: () -> Unit) {
    val scope = rememberCoroutineScope()
    val clipboard = LocalClipboard.current
    val context = LocalContext.current
    var name by remember { mutableStateOf("") }
    var pay by remember { mutableStateOf(true) }
    var receive by remember { mutableStateOf(true) }
    var budget by remember { mutableStateOf(DEFAULT_APP_BUDGET_SAT) }
    var period by remember { mutableStateOf(1) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var connected by remember { mutableStateOf<ConnectedApp?>(null) }
    var copied by remember { mutableStateOf(false) }
    // Its URI holds the key it pays with: kept out of screenshots.
    Sheet("Connect an app", dismiss = done, dismissable = !busy, secure = true) {
        when (val made = connected) {
            null -> {
                Field(name, "App name", "app-name") { name = it }
                Toggle("Pays", pay) { pay = it }
                Toggle("Is paid", receive) { receive = it }
                if (pay) {
                    Field(budget, "Budget, sat (blank: $DEFAULT_APP_BUDGET_SAT)", "app-budget", KeyboardType.Decimal) { budget = it }
                    Segmented(PERIODS.map { it.second }, period, Modifier.fillMaxWidth().padding(vertical = 8.dp)) { period = it }
                }
                // Never unlimited: blank is the default, which the bridge applies as well.
                val typedBudget = if (pay) msatOf(budget.ifBlank { DEFAULT_APP_BUDGET_SAT }) else null
                val ready = name.isNotBlank() && (pay || receive) && (!pay || typedBudget != null)
                BigButton("Connect", Modifier.fillMaxWidth().padding(top = 8.dp).testTag("connect"), enabled = ready && !busy, busy = busy) {
                    busy = true
                    val terms = AppTerms(name.trim(), pay, receive, null, typedBudget, PERIODS[period].first, null)
                    scope.launch {
                        engine.connectApp(url, terms).onSuccess { connected = it; error = null }.onFailure { error = explain(it) }
                        busy = false
                    }
                }
            }
            else -> {
                Say("Scan or paste this into ${made.app.name}. It is shown only now: whoever has it pays from this account.")
                Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
                    QrCode(made.uri, description = "Connection for ${made.app.name}")
                }
                Spacer(Modifier.height(12.dp))
                // Scanning keeps it off the clipboard, where other apps may read it.
                if (copied) Say(URI_COPIED)
                BigButton(if (copied) "Copied" else "Copy", Modifier.fillMaxWidth().testTag("copy-uri"), quiet = true) {
                    scope.launch { clipboard.setClipEntry(ClipEntry(secret("NWC", made.uri))) }
                    clearLater(context, made.uri)
                    copied = true
                }
                TextButton(onClick = done, modifier = Modifier.testTag("connected-done")) { Text("Done") }
            }
        }
        Waited(rememberWait(busy, failed = error != null))
        error?.let { Problem(it) }
    }
}

/** The notes imported of frozen bridges, each discarded once; more imported from an export pasted. */
@Composable
private fun ImportedPage(engine: Engine) {
    val scope = rememberCoroutineScope()
    var sources by remember { mutableStateOf<List<ImportSource>>(emptyList()) }
    var discarding by remember { mutableStateOf<ImportSource?>(null) }
    var typed by remember { mutableStateOf("") }
    var said by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    fun load() {
        scope.launch { engine.importedNotes().onSuccess { sources = it } }
    }
    LaunchedEffect(Unit) { load() }
    sources.forEach { s ->
        val stuck = if (s.locks > 0u) ", ${s.locks} stuck payments, ${msat(s.lockedMsat)}" else ""
        val sub = "${s.notes} notes, ${msat(s.amountMsat)}" + stuck + if (s.claimed > 0u) ", ${s.claimed} claimed" else ""
        Entry(s.source.take(16) + "…", Modifier.testTag("imported"), sub = sub, onClick = { discarding = s })
        Divider()
    }
    Field(typed, "Paste an export from a bridge", "import-text") { typed = it }
    FilledTonalButton(
        enabled = typed.isNotBlank(),
        onClick = {
            scope.launch {
                engine.importNotes(typed.trim())
                    .onSuccess { said = importedWords(it); error = null; typed = ""; load() }
                    .onFailure { error = explain(it); said = null }
            }
        },
        modifier = Modifier.padding(vertical = 8.dp).testTag("import-notes"),
    ) { Text("Import") }
    said?.let { Text(it, style = MaterialTheme.typography.bodyMedium) }
    error?.let { Problem(it) }
    discarding?.let { s ->
        Confirm(
            "Discard notes imported",
            "Forgets them here, for the bridge to be unfrozen: a note claimed in two contracts is void in both.",
            "Discard",
            dismiss = { discarding = null; load() },
        ) {
            engine.discardImported(s.source).map { "$it notes forgotten" }
        }
    }
}

/** A question in a sheet: `action` done once confirmed, what it came to said, the sheet left to close. */
@Composable
private fun Confirm(title: String, text: String, action: String, dismiss: () -> Unit, run: suspend () -> Result<String>) {
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var said by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    Sheet(title, dismiss = dismiss, dismissable = !busy) {
        Say(text)
        when (val done = said) {
            null -> BigButton(action, Modifier.fillMaxWidth().testTag("confirm"), danger = true, enabled = !busy, busy = busy) {
                busy = true
                scope.launch {
                    run().onSuccess { said = it; error = null }.onFailure { error = explain(it) }
                    busy = false
                }
            }
            else -> {
                Text(done, Modifier.testTag("confirmed"), style = MaterialTheme.typography.bodyLarge)
                TextButton(onClick = dismiss) { Text("Done") }
            }
        }
        error?.let { Problem(it) }
    }
}

/** A field of one line, labeled. */
@Composable
private fun Field(value: String, label: String, tag: String, type: KeyboardType = KeyboardType.Text, set: (String) -> Unit) {
    OutlinedTextField(
        value = value,
        onValueChange = set,
        modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp).testTag(tag),
        singleLine = true,
        label = { Text(label) },
        keyboardOptions = KeyboardOptions(keyboardType = type, imeAction = ImeAction.Next),
        shape = RoundedCornerShape(14.dp),
    )
}
