package org.licash.wallet.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import kotlinx.coroutines.launch
import org.licash.core.Activity
import org.licash.core.Contract
import org.licash.core.ContractQuote
import org.licash.core.ContractState
import org.licash.core.ForceCloseFees
import org.licash.core.Holding
import org.licash.core.Notes
import org.licash.core.PaidContractQuote
import org.licash.wallet.Engine
import org.licash.wallet.closeFailure
import org.licash.wallet.Ui
import org.licash.wallet.carriedOn
import org.licash.wallet.explain
import org.licash.wallet.MSAT_PER_SAT
import org.licash.wallet.msat
import org.licash.wallet.msatGroup
import org.licash.wallet.sat

/** Under the grayed balance of a hub whose contract is still opening. */
internal const val AFTER_OPENING = "After it opens"

/**
 * The button opening a contract: "Protect" only when something is not
 * protected that a contract could cover (what [HubCover.exposed] says, at
 * least the hub's `smallest` contract, [smallestContract]; any amount if
 * that is not known), else a "New contract" over what is held anyway.
 */
internal fun protectLabel(cover: HubCover, smallest: ULong?): String =
    if (cover.exposed > 0uL && cover.exposed >= (smallest ?: 0uL)) "Protect" else "New contract"

/** Whether `availableMsat` at a hub reaches [LEAST_PAYOUT], the least a cash-out pays out onchain. */
internal fun canCashOut(availableMsat: ULong): Boolean = availableMsat >= LEAST_PAYOUT * MSAT_PER_SAT

/** Said under a hub's buttons while what it holds is less than a cash-out takes. */
internal val CASH_OUT_LEAST = "Cash out takes at least ${sat(LEAST_PAYOUT)}."

/**
 * What "Protected now" says: `held` alone (msat) when all of it counts as
 * protected ([HubCover.protectedAll]), else `covered` of it, both to the same
 * decimals (`7,331.000 of 7,331.150 sat`).
 */
internal fun protectedNow(cover: HubCover, covered: ULong, held: ULong): String {
    if (cover.protectedAll) return msat(held)
    val (part, whole) = msatGroup(listOf(covered, held))
    return "${part.removeSuffix(" sat")} of $whole"
}

/**
 * What the contracts opening put in her balance at a hub, in msat, while
 * nothing is `available` there yet: what each funds, once it is not in. Zero
 * once anything is available, or nothing is coming.
 */
internal fun incomingMsat(contracts: List<Contract>, available: ULong): ULong =
    if (available > 0uL) {
        0uL
    } else {
        contracts.filter { it.state == ContractState.Opening && it.funded > 0uL && !it.fundedReceived }
            .sumOf { it.funded } * MSAT_PER_SAT
    }

/**
 * What is held at one hub, and what to do with it: cash it out, protect
 * it. Its protections, each opening on a tap; what the hub charges, once
 * asked. In advanced mode, the notes held there and moving them to
 * another hub too.
 */
@Composable
internal fun HubPage(
    engine: Engine,
    ui: Ui,
    holding: Holding,
    others: List<Holding>,
    notes: List<Notes>,
    cashOut: (hub: String, amount: ULong?) -> Unit,
    payOwn: (link: String, address: String) -> Unit,
    fail: (String) -> Unit,
    changed: () -> Unit,
    open: (Activity) -> Unit,
    protectNow: Boolean = false,
    receiveOnchain: (() -> Unit)? = null,
) {
    val scope = rememberCoroutineScope()
    val hub = ui.hubs.find { sameHub(it.url, holding.hub) }
    val now = System.currentTimeMillis() / 1000
    // One closed with its hub still shows while its fold is awaited: her notes are out of her balance.
    val covers = ui.contracts.filter {
        sameHub(it.hub, holding.hub) &&
            (ui.developer || shown(it, now) || ui.recoveries.any { r -> r.id == it.id && carriedOn(r) })
    }
    val opening = ui.opening?.let { sameHub(it, holding.hub) } == true
    // Paid for with notes, waiting for its coin on Bitcoin to be set up on.
    val paidHere = ui.paid.filter { sameHub(it.hub, holding.hub) }
    // One being set up shows the step it is at in its own row, once it has one.
    val stepping = covers.any { it.state == ContractState.Opening && it.step != null }
    // In msat, as notes count.
    val held = holding.availableMsat + holding.pendingMsat
    // Protecting: the hub asked what it costs, then what it quotes.
    var quoting by remember { mutableStateOf(false) }
    val quoteWait = rememberWait(quoting)
    var quote by remember { mutableStateOf<ContractQuote?>(null) }
    var paidQuote by remember { mutableStateOf<PaidContractQuote?>(null) }
    // Paid for with notes from the sheet choosing it: asked, and refused if it was.
    var buying by remember { mutableStateOf(false) }
    var refused by remember { mutableStateOf<Refused?>(null) }
    var paying by remember { mutableStateOf(false) }
    var ending by remember { mutableStateOf<Contract?>(null) }
    var forcing by remember { mutableStateOf<Contract?>(null) }
    // The fees of the one forced, once checked, and whether they were read.
    var forceFees by remember { mutableStateOf<ForceCloseFees?>(null) }
    var forceFeesRead by remember { mutableStateOf(false) }
    // How long the one forced takes at most, as signed, once read.
    var exitBlocks by remember { mutableStateOf<UInt?>(null) }
    // A close of `ending` or `forcing`, asked and not done: the sheet may be left, it goes on.
    var closing by remember { mutableStateOf(false) }
    var closeError by remember { mutableStateOf<String?>(null) }
    val closeWait = rememberWait(closing)
    val feel = rememberFeel()
    var canceling by remember { mutableStateOf<String?>(null) }
    var cancelingBusy by remember { mutableStateOf(false) }
    var allowing by remember { mutableStateOf<String?>(null) }
    var allowingBusy by remember { mutableStateOf(false) }
    var fees by remember { mutableStateOf(false) }
    var moving by remember { mutableStateOf(false) }
    val cover = hubCover(holding.hub, holding, ui.contracts, notes)
    // Not protected and worth a contract: protect it or cash part out, until dismissed.
    var dismissed by remember(holding.hub) { mutableStateOf(engine.prefs.unprotectedDismissed(holding.hub)) }
    val suggest = suggestProtecting(cover, hub, dismissed)

    fun protect() {
        quoting = true
        refused = null
        scope.launch {
            engine.contractQuote(holding.hub).fold({ quote = it }, { fail(explain(it)) })
            quoting = false
        }
    }

    // With no coin on Bitcoin: one paid for with the notes here, of `cap` over `blocks` if chosen, a coin of `coin` sat at least.
    fun payWithNotes(cap: ULong?, blocks: UInt?, coin: ULong? = null) {
        quote = null
        quoting = true
        scope.launch {
            engine.paidContractQuote(holding.hub, cap, blocks, coin).fold({ paidQuote = it }, { fail(explain(it)) })
            quoting = false
        }
    }

    // The same from the sheet choosing it, left open while asked: refused, it says why there, or as any
    // failure once the sheet was closed meanwhile.
    fun buy(cap: ULong, blocks: UInt, coin: ULong) {
        buying = true
        refused = null
        scope.launch {
            engine.paidContractQuote(holding.hub, cap, blocks, coin).fold(
                {
                    quote = null
                    paidQuote = it
                },
                { if (quote != null) refused = Refused(coin, explain(it)) else fail(explain(it)) },
            )
            buying = false
        }
    }

    // Asked for from a step: its protection at once, as if Protect were tapped.
    LaunchedEffect(holding.hub, protectNow) {
        if (protectNow && hub?.contracts != null && ui.opening == null && paidHere.isEmpty()) protect()
    }
    // Nothing in her balance yet, but a contract opening will put some in: that, grayed, with when.
    val incoming = incomingMsat(covers, holding.availableMsat)
    if (incoming > 0uL) {
        Text(
            // Its color is already the quiet one.
            withFraction(msat(incoming), 0.5.em),
            modifier = Modifier.padding(horizontal = 4.dp, vertical = 8.dp).testTag("hub-projected"),
            style = Heading,
            color = MaterialTheme.colorScheme.outline,
        )
        Text(
            AFTER_OPENING,
            modifier = Modifier.padding(horizontal = 4.dp),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    } else {
        Text(figureFraction(msat(holding.availableMsat)), modifier = Modifier.padding(horizontal = 4.dp, vertical = 8.dp), style = Heading)
    }
    if (holding.pendingMsat > 0uL) Line("Settling", msat(holding.pendingMsat), Modifier.padding(horizontal = 4.dp))
    // How much of it its contracts cover, what they leave out, the room they have left.
    cover.says?.let {
        CoverBar(cover, Modifier.padding(horizontal = 4.dp, vertical = 4.dp))
        Text(
            // Its notes counted in advanced mode only.
            if (ui.developer) "$it · ${cover.noteWords}" else it,
            modifier = Modifier.padding(horizontal = 4.dp).testTag("hub-cover"),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
    Spacer(Modifier.height(12.dp))
    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        BigButton(
            "Cash out",
            Modifier.weight(1f).testTag("cash-out"),
            enabled = canCashOut(holding.availableMsat),
            quiet = true,
        ) { cashOut(holding.hub, null) }
        if (hub?.contracts != null && ui.opening == null && paidHere.isEmpty()) {
            BigButton(
                if (quoting) "Asking…" else protectLabel(cover, smallestContract(hub)),
                Modifier.weight(1f).testTag("open-contract"),
                busy = quoting,
            ) { protect() }
        }
    }
    if (holding.availableMsat > 0uL && !canCashOut(holding.availableMsat)) {
        Text(
            CASH_OUT_LEAST,
            modifier = Modifier.padding(horizontal = 4.dp, vertical = 4.dp).testTag("cash-out-least"),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
    Waited(quoteWait, Modifier.padding(horizontal = 4.dp, vertical = 4.dp))
    if (suggest && ui.opening == null) {
        Group("Not protected") {
            Text(
                unprotectedWords(cover.exposed, holding.hub),
                modifier = Modifier.padding(vertical = 12.dp).testTag("unprotected"),
                style = MaterialTheme.typography.bodyMedium,
            )
            Row(Modifier.padding(bottom = 12.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                BigButton(
                    if (quoting) "Asking…" else "Protect",
                    Modifier.weight(1f).testTag("suggest-protect"),
                    busy = quoting,
                ) { protect() }
                BigButton("Cash out part", Modifier.weight(1f).testTag("suggest-cash-out"), quiet = true) {
                    cashOut(holding.hub, cover.exposed)
                }
            }
            TextButton(onClick = {
                engine.prefs.dismissUnprotected(holding.hub, cover.exposed)
                dismissed = cover.exposed
            }, Modifier.testTag("suggest-dismiss")) { Text("Not now") }
        }
    }
    if (covers.isNotEmpty() || opening || paidHere.isNotEmpty()) {
        Group("Contracts") {
            // Of what is held here, how much those running protect.
            if (covers.any { it.state == ContractState.Protecting }) {
                Line("Protected now", protectedNow(cover, covers.sumOf { it.coversMsat }, held), tag = "hub-covered")
                Divider()
            }
            covers.forEachIndexed { i, c ->
                if (i > 0) Divider()
                CoverRow(
                    c,
                    ui.chain.height,
                    ui.network,
                    ui.developer,
                    recovery = ui.recoveries.find { it.id == c.id },
                    safety = { engine.contractSafety(c.id).getOrNull() },
                    inspection = { engine.contractInspection(c.id).getOrNull() },
                    explorer = engine::explorerAddress,
                    link = engine::explorerLink,
                    end = { ending = c },
                    forceClose = { forcing = c },
                    giveUp = { canceling = c.id },
                    allowFee = { allowing = c.id },
                )
            }
            if (opening && !stepping) {
                if (covers.isNotEmpty()) Divider()
                Entry("Setting up", sub = if (ui.openWaits) CATCHING_UP_FIRST else SETUP_TAKES, tag = "opening")
                LinearProgressIndicator(Modifier.fillMaxWidth().padding(bottom = 12.dp))
                // Nothing asked of the hub yet: to cancel.
                if (ui.openWaits) {
                    TextButton(onClick = engine::cancelOpening, modifier = Modifier.testTag("cancel-opening")) { Text("Cancel") }
                }
            }
            paidHere.forEachIndexed { i, p ->
                if (i > 0 || covers.isNotEmpty() || (opening && !stepping)) Divider()
                Entry("Setting up", sub = paidWaits(p.value), tag = "opening-paid")
            }
        }
    }
    Group("") {
        Entry("Fees and limits", onClick = { fees = true })
        if (ui.developer && others.size >= 2 && holding.availableMsat > 0uL) {
            Divider()
            Entry("Move to another hub", modifier = Modifier.testTag("move"), onClick = { moving = true })
        }
    }
    if (ui.developer) {
        Group("Notes") {
            if (notes.isEmpty()) Entry("None")
            NoteList(notes)
        }
    }

    if (fees && hub != null) HubFees(hub) { fees = false }
    quote?.let { q ->
        // Of terms chosen, if the hub lets them be: paid, whole, from a coin
        // held that a contract takes.
        val range = q.range
        if (range != null) {
            ChooseSheet(
                q,
                range,
                q.coins,
                cover,
                open = { chosen, price ->
                    quote = null
                    engine.openContract(q.hub, price, chosen)
                },
                dismiss = {
                    quote = null
                    refused = null
                },
                hub = engine.called(q.hub),
                payWithNotes = ::buy,
                receiveOnchain = receiveOnchain?.let { go ->
                    {
                        quote = null
                        go()
                    }
                },
                intent = intentOf(engine.prefs.intent),
                chooseIntent = { engine.prefs.intent = it.name },
                asking = buying,
                refused = refused,
                cashOut = { coin ->
                    quote = null
                    scope.launch {
                        engine.bitcoinAddress().fold(
                            { payOwn("bitcoin:$it?amount=${btc(coin)}", it) },
                            { fail(explain(it)) },
                        )
                    }
                },
            )
        } else {
            ProtectSheet(
                q,
                engine.called(q.hub),
                open = {
                    quote = null
                    engine.openContract(q.hub, q.price)
                },
                payWithNotes = { payWithNotes(null, null) },
                cashOutFirst = {
                    quote = null
                    scope.launch {
                        engine.bitcoinAddress().fold(
                            { payOwn("bitcoin:$it?amount=${btc(q.price + FIXED_PART)}", it) },
                            { fail(explain(it)) },
                        )
                    }
                },
                dismiss = { quote = null },
            )
        }
    }
    paidQuote?.let { q ->
        PaidSheet(
            q,
            engine.called(q.hub),
            busy = paying,
            pay = {
                paying = true
                scope.launch {
                    val paid = engine.openPaidContract(q)
                    paidQuote = null
                    paying = false
                    paid.onFailure { fail(explain(it)) }
                }
            },
            dismiss = { if (!paying) paidQuote = null },
        )
    }
    ending?.let { c ->
        EndSheet(
            c,
            ui.chain.height,
            // Claimed on Bitcoin in whole sat.
            holding.availableMsat / MSAT_PER_SAT,
            busy = closing,
            error = closeError,
            wait = closeWait,
            cashOut = {
                ending = null
                cashOut(c.hub, null)
            },
            close = {
                closing = true
                closeError = null
                scope.launch {
                    engine.closeContract(c.id).await()
                        .onSuccess {
                            ending = null
                            feel.confirm()
                        }
                        .onFailure {
                            closeError = closeFailure(explain(it))
                            feel.reject()
                        }
                    closing = false
                }
            },
            dismiss = {
                ending = null
                closeError = null
            },
        )
    }
    forcing?.let { c ->
        LaunchedEffect(c.id) {
            exitBlocks = null
            forceFees = null
            forceFeesRead = false
            forceFees = engine.forceCloseFees(c.id).getOrNull()
            forceFeesRead = true
            exitBlocks = engine.contractSafety(c.id).getOrNull()?.exitBlocks
        }
        ForceSheet(
            c,
            held / MSAT_PER_SAT,
            forceFees,
            forceFeesRead,
            elsewhere = ui.balance.notesMsat.let { if (it > held) (it - held) / MSAT_PER_SAT else 0uL },
            exitBlocks = exitBlocks,
            trying = triesDisputes(ui.developer, ui.network),
            busy = closing,
            error = closeError,
            wait = closeWait,
            force = { trial ->
                closing = true
                closeError = null
                scope.launch {
                    engine.forceClose(c.id, trial).await()
                        .onSuccess {
                            forcing = null
                            forceFees = null
                            feel.confirm()
                        }
                        .onFailure {
                            closeError = explain(it)
                            feel.reject()
                        }
                    closing = false
                }
            },
            dismiss = {
                forcing = null
                forceFees = null
                closeError = null
            },
        )
    }
    canceling?.let { id ->
        GiveUpSheet(
            recovery = ui.recoveries.find { it.id == id },
            busy = cancelingBusy,
            confirm = {
                cancelingBusy = true
                scope.launch {
                    engine.giveUpRecovery(id).fold(
                        { canceling = null },
                        { canceling = null; fail("Couldn't cancel closing: ${explain(it)}") },
                    )
                    cancelingBusy = false
                }
            },
            dismiss = { if (!cancelingBusy) canceling = null },
        )
    }
    allowing?.let { id ->
        AllowFeeSheet(
            recovery = ui.recoveries.find { it.id == id },
            busy = allowingBusy,
            allow = { sats ->
                allowingBusy = true
                scope.launch {
                    engine.allowPublicationFee(id, sats).fold(
                        { allowing = null },
                        { allowing = null; fail("Couldn't allow the fee: ${explain(it)}") },
                    )
                    allowingBusy = false
                }
            },
            dismiss = { if (!allowingBusy) allowing = null },
        )
    }
    if (moving) {
        MoveSheet(
            engine,
            holding,
            others,
            // Under way: its line of the history shows how it goes, to the end.
            moved = { line ->
                moving = false
                changed()
                open(line)
            },
            dismiss = { moving = false },
        )
    }
}
