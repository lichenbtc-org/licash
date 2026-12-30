package org.licash.wallet.ui

import android.net.Uri
import android.content.ClipData
import android.content.Intent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import org.licash.core.ClosePreview
import org.licash.core.Contract
import org.licash.core.PaidContractQuote
import org.licash.core.ContractSafety
import org.licash.core.ContractInspection
import org.licash.core.ContractState
import org.licash.core.DisputeTrial
import org.licash.core.FeeCheck
import org.licash.core.ForceCloseFees
import org.licash.core.Network
import org.licash.core.OpeningStep
import org.licash.core.Recovery
import org.licash.core.SendableCoin
import org.licash.core.StepMark
import org.licash.core.RecoveryStage
import org.licash.core.blockSeconds
import org.licash.wallet.HUB_UNREACHABLE
import org.licash.wallet.NOTES_UNRECEIVED
import org.licash.wallet.RESTORED_CLOSE_SAYS
import kotlinx.coroutines.launch
import org.licash.wallet.digits
import org.licash.wallet.sat
import org.licash.wallet.share
import org.licash.wallet.safetyStatus
import org.licash.wallet.checkInHours
import org.licash.wallet.msat
import org.licash.wallet.msatDigits
import org.licash.wallet.msatGroup
import org.licash.wallet.satToMsat

/**
 * A protection at a hub, in a row: how much it covers, how long it has
 * left and where it stands, and what it is worth, never folded away. A
 * tap unfolds the rest. Once forced closed (`recovery`), where that
 * stands instead; in advanced mode, forcing it closed.
 */
@Composable
internal fun CoverRow(
    c: Contract,
    height: Int,
    network: Network,
    developer: Boolean,
    recovery: Recovery?,
    end: () -> Unit,
    forceClose: () -> Unit,
    giveUp: () -> Unit,
    held: ULong = 0uL,
    allowFee: () -> Unit = {},
    safety: suspend () -> ContractSafety? = { null },
    inspection: suspend () -> ContractInspection? = { null },
    explorer: (String) -> String? = { null },
    link: (String) -> String? = { null },
    ready: suspend () -> String? = { null },
) {
    val colors = MaterialTheme.colorScheme
    val context = LocalContext.current
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    val copy: (String, String) -> Unit = { label, text ->
        scope.launch { clipboard.setClipEntry(ClipEntry(ClipData.newPlainText(label, text))) }
    }
    val view: (String) -> Unit = { url ->
        runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) }
    }
    val blockSecs = LocalBlockSeconds.current
    val cover = cover(c, height, blockSecs)
    val forcing = recovery?.let { forcing(it, height, blockSecs) }
    val closing = recovery?.stage == RecoveryStage.FOLDING
    var open by rememberSaveable(c.id) { mutableStateOf(false) }
    var plan by remember(c.id) { mutableStateOf<ContractSafety?>(null) }
    var details by remember(c.id) { mutableStateOf<ContractInspection?>(null) }
    LaunchedEffect(open, c.id, c.state) {
        if (open) {
            if (recovery == null) plan = safety()
            details = inspection()
        }
    }
    // What a forced close would still lack, read apart: the fee check may wait on the explorer.
    var readiness by remember(c.id) { mutableStateOf<String?>(null) }
    LaunchedEffect(open, c.id, c.state) {
        readiness = if (open && cover.on && recovery == null) ready() else null
    }
    // While it is set up: the step it is at.
    val step = c.step?.takeIf { c.secondsLeft > 0uL }
    val tint = when {
        forcing != null -> if (forcing.failed) colors.error else colors.tertiary
        cover.failed -> colors.error
        cover.on -> colors.primary
        else -> colors.onSurfaceVariant
    }
    Column(Modifier.fillMaxWidth().testTag("contract")) {
        Row(
            Modifier.fillMaxWidth().clickable { open = !open }.heightIn(min = 56.dp).padding(vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                if (cover.on) Glyphs.shield else Glyphs.shieldOff,
                contentDescription = null,
                Modifier.size(20.dp),
                tint = tint,
            )
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f)) {
                Text("Up to ${sat(c.cap)}", style = MaterialTheme.typography.bodyLarge, maxLines = 1)
                (if (closing) null else forcing?.says ?: step?.let { timeLeft(c) } ?: cover.left)?.let {
                    Text(
                        it,
                        modifier = if (step != null) Modifier.testTag("contract-step") else Modifier,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.onSurfaceVariant,
                    )
                }
                // What it waits on and how fast what it sends and gets goes, in advanced mode alone.
                if (developer && forcing == null && step != null) {
                    Text(
                        setupSays(step),
                        modifier = Modifier.testTag("contract-waits"),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.onSurfaceVariant,
                    )
                }
                c.transfer?.takeIf { developer && forcing == null && step != null }?.let {
                    Text(
                        transferred(it, busy = c.step is OpeningStep.Preparing),
                        modifier = Modifier.testTag("contract-transfer"),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.onSurfaceVariant,
                    )
                }
            }
            Text(
                forcing?.stands ?: cover.stands,
                Modifier.testTag("contract-state"),
                style = MaterialTheme.typography.labelLarge,
                color = tint,
            )
            Icon(
                if (open) Icons.Default.KeyboardArrowUp else Icons.Default.KeyboardArrowDown,
                contentDescription = if (open) "Hide" else "Show",
                tint = colors.onSurfaceVariant,
            )
        }
        // What it is worth, in sight while it runs: nobody is to count on what protects nothing.
        step?.let {
            LinearProgressIndicator(
                progress = { openingBar(c) },
                modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp),
            )
        }
        if (cover.runs && recovery == null) Worth(c.mock)
        if (closing) {
            forcing?.says?.let {
                Text(
                    it,
                    modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp).testTag("contract-closing"),
                    style = MaterialTheme.typography.bodyMedium,
                )
            }
        }
        if (recovery == null && cover.held && c.state != ContractState.Ending) {
            val waiting = notesPending(c)
            if (waiting) {
                Text(
                    NOTES_UNRECEIVED,
                    modifier = Modifier.testTag("close-waits"),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.onSurfaceVariant,
                )
            }
            TextButton(onClick = end, enabled = !waiting, modifier = Modifier.testTag("close-contract")) { Text("Close contract") }
        }
        AnimatedVisibility(open) {
            Column {
                if (recovery != null) {
                    Forced(recovery, c.reserve, developer, forceClose, giveUp, allowFee, height, copy, link, view)
                } else {
                    Unfolded(c, cover, developer, forceClose, plan, height, network, copy, held, readiness)
                }
                details?.let { ContractLayout(it, explorer, ended = !(cover.held || cover.runs), copy = copy) }
            }
        }
    }
}

/**
 * Its lock and the rest of what was signed. Once `ended`, the lock is
 * what it was, not what it holds: behind the technical details, said as
 * past.
 */
@Composable
private fun ContractLayout(info: ContractInspection, explorer: (String) -> String?, ended: Boolean, copy: (String, String) -> Unit) {
    val context = LocalContext.current
    var technical by remember(info.address) { mutableStateOf(false) }
    if (!ended) Lock(info, ended = false)
    explorer(info.address)?.let { link ->
        Entry("View contract onchain", tag = "contract-explorer", onClick = {
            runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(link))) }
        })
    }
    TextButton(onClick = { technical = !technical }, modifier = Modifier.testTag("contract-technical")) {
        Text(if (technical) "Hide technical details" else "Technical details")
    }
    if (technical) {
        if (ended) Lock(info, ended = true)
        Line("Type", "Native corrected")
        Line("Graph version", digits(info.graphVersion.toULong()))
        Line("Claim note limit", digits(info.noteLimit.toULong()))
        Fact("Keyset", info.keyset, copy, tag = "contract-keyset")
        Fact("Hub program", info.program, copy, tag = "contract-program")
        if (info.payoutUnit > 0uL) {
            Line("Payout unit", sat(info.payoutUnit))
            Row(verticalAlignment = Alignment.CenterVertically) {
                Line("Smallest dispute output", sat(info.smallestOutput), Modifier.weight(1f), tag = "contract-smallest-output")
                Info("Smallest dispute output", OUTPUT_MEANS, Modifier.testTag("output-info"))
            }
            if (info.extraOutput > 0uL) Line("Extra output", sat(info.extraOutput))
        }
        Fact("Address", info.address, copy, tag = "contract-address")
    }
}

/**
 * One lock, split into its payout pool and reserves, what each means once
 * asked; `ended`, as it was. The claim cap is a limit inside the pool,
 * never another slice of the same bitcoin: said apart only where it is
 * less than the pool.
 */
@Composable
private fun Lock(info: ContractInspection, ended: Boolean) {
    val colors = MaterialTheme.colorScheme
    Row(verticalAlignment = Alignment.CenterVertically) {
        Line(lockedLabel(ended), sat(info.locked), Modifier.weight(1f), tag = "contract-locked")
        Info(lockedLabel(ended), lockMeans(info.holderReserve), Modifier.testTag("lock-info"))
    }
    // One bar each, each sized against the largest: told apart by color and by a name, never one bar of three.
    val parts = listOf(
        Triple("Payout pool", info.payoutPool, colors.primary) to "contract-split-pool",
        Triple("Your reserve", info.holderReserve, colors.reserve) to "contract-split-mine",
        Triple("Hub reserve", info.hubReserve, colors.hubReserve) to "contract-split-hub",
    )
    val largest = parts.maxOf { it.first.second }
    Column(Modifier.fillMaxWidth().testTag("contract-split"), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        parts.forEach { (part, tag) ->
            val (label, amount, color) = part
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(10.dp).clip(CircleShape).background(color))
                Spacer(Modifier.width(8.dp))
                Text(label, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                Text(sat(amount), style = Amounts)
            }
            Box(Modifier.fillMaxWidth().height(8.dp).clip(RoundedCornerShape(4.dp)).background(colors.surfaceVariant)) {
                Box(Modifier.fillMaxWidth(splitFraction(amount, largest)).fillMaxHeight().background(color).testTag(tag))
            }
        }
    }
    if (info.holderReserve == 0uL) Say(NO_RESERVE_SAYS)
    if (claimApart(info)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Line("Maximum claim", sat(info.claimLimit.toULong()), Modifier.weight(1f))
            Info("Maximum claim", CLAIM_MEANS, Modifier.testTag("claim-info"))
        }
    }
}

/** How much of a bar `amount` fills, `largest` the longest bar: whole for the largest, a sliver at least while there is any. */
internal fun splitFraction(amount: ULong, largest: ULong): Float =
    if (amount == 0uL || largest == 0uL) 0f else (amount.toDouble() / largest.toDouble()).toFloat().coerceIn(0.02f, 1f)

/** What a vault's lock is called: while it runs, or `ended`, as it was. */
internal fun lockedLabel(ended: Boolean): String = if (ended) "Was locked onchain" else "Locked onchain"

/** Whether its claim limit is said apart from its pool: only when it is less. */
internal fun claimApart(info: ContractInspection): Boolean = info.claimLimit.toULong() < info.payoutPool

/** What a vault's lock and its parts are, said once asked. */
internal fun lockMeans(reserve: ULong): String = "The bitcoin your contract locks onchain, mostly the hub's. The payout pool is what a " +
    "recovery can pay your notes from, up to the contract's cap. " +
    (if (reserve > 0uL) "Your reserve pays a recovery's Bitcoin fees and otherwise comes back to you."
    else "You have no reserve in it: a recovery's Bitcoin fees are paid from your own onchain coins.") +
    " The hub's reserve is yours too if the hub answers a recovery and fails to back its answer."

/** Said under the lock of a contract that holds no reserve of hers: what pays a forced close instead. */
internal const val NO_RESERVE_SAYS = "You have no reserve in this contract: a forced close is paid from your own " +
    "onchain coins, and Licash won't start one without them."

/** What the smallest dispute output is. */
internal const val OUTPUT_MEANS = "A claim through a dispute is paid in outputs of powers of two of this size; less than it is rounded down."

/** What the claim limit is, beside the pool. */
internal const val CLAIM_MEANS = "The most a recovery claims, inside the pool, not extra bitcoin. " +
    "The recovery outcome decides how the pool and reserves are paid."

/** A protection's row unfolded: what it covers and costs; forcing it closed (its close with the hub is on its folded card). */
@Composable
private fun Unfolded(
    c: Contract,
    cover: Cover,
    developer: Boolean,
    forceClose: () -> Unit,
    safety: ContractSafety?,
    height: Int,
    network: Network,
    copy: (String, String) -> Unit,
    held: ULong = 0uL,
    readiness: String? = null,
) {
    val state = c.state
    if (state is ContractState.Failed) Line("Why", state.reason)
    // Of what its hub holds, those ending first covering first.
    // What was paid, its reserve apart where its terms are read: hers, in her balance.
    val known = c.reserve?.takeIf { it <= c.price }
    val cost = c.price - (known ?: 0uL)
    // The amounts of this card, read against each other: all to the same decimals (a row not shown holds none).
    val said = msatGroup(listOf(if (cover.on) c.coversMsat else 0uL, satToMsat(cost), satToMsat(known ?: 0uL)))
    if (cover.on) Line("Covers now", said[0], tag = "covers")
    if (!cover.failed) {
        if (known == null) {
            Line("Paid", said[1], tag = "contract-paid")
        } else {
            // A plain row: what it is made of is shown once, in the opening's bar.
            Line("Cost", said[1], tag = "contract-cost", share = share(satToMsat(cost), satToMsat(c.cap)))
            if (known > 0uL) Line("Reserve, stays yours", said[2], tag = "contract-reserve")
        }
    }
    // What she funded of it herself: hers once issued, else its recovery claims it.
    if (c.funded > 0uL && !cover.failed) {
        Line("You funded", "${sat(c.funded)} · ${if (c.fundedReceived) "in your balance" else "on its way"}", tag = "contract-funded")
    }
    val now = System.currentTimeMillis() / 1000
    val blockSecs = blockSeconds(network)
    // Its blocks, in advanced mode alone: when it is to be renewed by, protects until and ends by itself.
    if (developer) {
        if (cover.on) Line("Renew by", atBlock(c.renewal(), height, blockSecs, now))
        Line("Protects until", atBlock(c.protectsUntil, height, blockSecs, now))
        cover.ends?.let { Line("Ends by itself in", it) }
    }
    if (cover.held) {
        // The latest day to come back and act, at a glance; what it means, when tapped.
        safety?.let {
            var planning by remember { mutableStateOf(false) }
            val status = safetyStatus(it, height, developer) { block -> blockDay(block, height, blockSecs, now) }
            Line("Come back by", status, tag = "planning", onClick = { planning = true })
            if (planning) {
                Sheet("Come back by", dismiss = { planning = false }) {
                    Line("Your exit margin", span(it.exitMargin.toLong(), blockSecs))
                    Line("During a forced close", "Come online at least every ${checkInHours(it.challengeWindow, blockSecs)} hours")
                    Say(
                        "A guide, not a promise. Come back earlier to leave time for confirmation. Stay online: " +
                            "the wallet checks the hub's proof and must challenge a bad one within ${span(it.challengeWindow.toLong(), blockSecs)}.",
                    )
                }
            }
        }
    }
    if (developer) {
        Line("Paid from", "A coin of ${sat(c.paidFrom)}")
        Line("Closes at", atBlock(c.closesAt, height, blockSecs, now))
    }
    // Its id and funding: to quote to the hub or to look up, copied whole on a tap.
    Fact("Contract id", short(c.id), copy, copied = c.id, tag = "contract-id")
    if (developer) c.funding?.let { Fact("Funding transaction", it, copy, tag = "contract-funding") }
    if (state == ContractState.Ending) {
        Text(
            endedSays(held),
            modifier = Modifier.testTag("ended-says"),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    } else if (cover.held) {
        if (cover.on && readiness != null) {
            Text(
                readiness,
                modifier = Modifier.testTag("force-ready"),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        // Its hub silent: what it holds claimed on Bitcoin, unilaterally, after the sheet's confirmation.
        if (cover.on) {
            TextButton(onClick = forceClose, modifier = Modifier.testTag("force-close")) {
                if (developer) {
                    Text("Force close contract", color = MaterialTheme.colorScheme.error)
                } else {
                    Text("Hub not responding?")
                }
            }
        }
    }
}

/**
 * A protection forced closed, unfolded: what it claimed, what stopped it,
 * giving it up while it may be, and allowing its claim a higher fee once
 * the reserve's falls short.
 */
@Composable
private fun Forced(
    r: Recovery,
    reserve: ULong?,
    developer: Boolean,
    continueClosing: () -> Unit,
    giveUp: () -> Unit,
    allowFee: () -> Unit,
    height: Int,
    copy: (String, String) -> Unit,
    link: (String) -> String?,
    open: (String) -> Unit,
) {
    // A core older than its steps says none: the transactions are rows, as before.
    val timeline = r.steps.isNotEmpty()
    if (!timeline) Line("Claimed", sat(r.claimed), tag = "recovery-claimed")
    r.corrected?.let {
        Line("Owed, the hub says", sat(it), tag = "recovery-corrected")
        Say(if (reserve == 0uL) "Before Bitcoin fees." else "Before reserves and Bitcoin fees.")
    }
    r.received?.let {
        Line("Back onchain", sat(it), tag = "recovery-received")
        Say(if (reserve == 0uL) RECEIVED_MEANS_NO_RESERVE else RECEIVED_MEANS)
    }
    if (r.stage == RecoveryStage.ANSWERED && height > 0) r.deadline?.let {
        Line("Hub's time left to prove", "${it.toLong().minus(height).coerceAtLeast(0)} blocks")
    }
    if (r.feeCapped) {
        Line(
            "Stopped by", if (reserve == 0uL) "The fee it is set to pay" else "The fee its reserve pays",
            tag = "recovery-fee-capped",
        )
        if (developer) r.error?.let { Say(it) }
    } else {
        r.error?.let { Line("Stopped by", it) }
    }
    if (timeline) Timeline(r, height, copy, link, open)
    if (developer) {
        val blockSecs = LocalBlockSeconds.current
        val now = System.currentTimeMillis() / 1000
        r.nextAt?.let { Line("Next step at", atBlock(it, height, blockSecs, now)) }
        if (!timeline) {
            r.request?.let { Line("Request", it.take(16) + "…") }
            r.publication?.let { Line("Claim", it.take(16) + "…") }
            r.timeout?.let { Line("Payback", it.take(16) + "…") }
            r.response?.let { Line("Hub's answer", it.take(16) + "…") }
        }
        r.deadline?.let { Line("Hub proves by", atBlock(it, height, blockSecs, now)) }
        if (!timeline) {
            r.assertion?.let { Line("Hub's proof", it.take(16) + "…") }
            // On a timeout, its payback is its payout: said once.
            r.payout?.takeIf { it != r.timeout }?.let { Line("Payout", it.take(16) + "…") }
            r.sweep?.let { Line("Sweep", it.take(16) + "…") }
            r.fold?.let { Line("Fold", it.take(16) + "…") }
        }
    }
    Fact("Contract id", short(r.id), copy, copied = r.id, tag = "contract-id")
    if (r.error?.startsWith("Restored backup:") == true) {
        TextButton(onClick = continueClosing, modifier = Modifier.testTag("continue-recovery")) { Text("Continue closing") }
    }
    if (r.feeCapped) {
        TextButton(onClick = allowFee, modifier = Modifier.testTag("allow-publication-fee")) { Text("Allow a higher fee") }
    }
    if (forcing(r, height).revocable) {
        TextButton(onClick = giveUp, modifier = Modifier.testTag("give-up-recovery")) { Text("Cancel closing") }
    }
}

/**
 * The path a forced close takes, step by step, as the core lists it: each
 * in its words ([stepTitle], [stepDetail]), its transaction, once known,
 * copied whole on a tap and linked to the block explorer if there is one.
 */
@Composable
private fun Timeline(
    r: Recovery,
    height: Int,
    copy: (String, String) -> Unit,
    link: (String) -> String?,
    open: (String) -> Unit,
) {
    val blockSecs = LocalBlockSeconds.current
    val now = System.currentTimeMillis() / 1000
    Column(Modifier.fillMaxWidth().testTag("recovery-steps")) {
        r.steps.forEachIndexed { i, step ->
            val title = stepTitle(step.kind, step.mark == StepMark.DONE)
            val txid = step.txid
            Step(
                mark = stepMark(step),
                title = title,
                detail = stepDetail(step, r.proved, height, blockSecs, now),
                last = i == r.steps.lastIndex,
                action = txid?.let(link)?.let { url -> "View" to { open(url) } },
                content = if (txid != null) {
                    { Fact("Transaction", short(txid), copy, copied = txid, tag = "step-txid $title") }
                } else {
                    null
                },
            )
        }
    }
}

/** What came back onchain is, beside what was claimed. */
internal const val RECEIVED_MEANS = "Your claim with your reserve, after Bitcoin fees."

/** The same where the contract holds no reserve of hers. */
internal const val RECEIVED_MEANS_NO_RESERVE = "Your claim, after Bitcoin fees."

/** Why a higher fee is asked, for a contract of `reserve` hers (0: none, her onchain coins pay all of it). */
internal fun allowFeeSays(reserve: ULong?): String = if (reserve == 0uL) {
    "Fees on Bitcoin are higher than the fee set for publishing this contract's claim, which your onchain " +
        "coins pay. Allow a higher total fee for it: it comes from your onchain coins."
} else {
    "Fees on Bitcoin are higher than this contract's reserve pays for publishing its claim. " +
        "Allow a total fee for it: what the reserve does not cover comes from your onchain coins."
}

/** What the fee sheet says of the time a claim has to be in a block. */
internal fun publishWindowSays(window: PublishWindow): String = when (window) {
    is PublishWindow.Left -> {
        val blocks = if (window.blocks == 1L) "1 block" else "${digits(window.blocks.toULong())} blocks"
        "It must be in a block within about ${window.span} ($blocks), or the close fails and what it claimed is lost."
    }
    PublishWindow.Unknown ->
        "It must be in a block soon, or the close fails and what it claimed is lost. " +
            "How long is left is not known: allow it now."
    PublishWindow.Passed ->
        "Its time has run out: the hub can now take back what it claimed, and the close fails if it does. " +
            "It can still get in a block first: allow it now."
}

/**
 * Let a forced close's claim pay up to a total fee she types, past what
 * its reserve pays, the rest from her coins on Bitcoin. Her claim must be
 * in a block within its window, from the contract's terms, or what it
 * claimed is lost: said at the chain's `height`, 0 while unknown.
 */
@Composable
internal fun AllowFeeSheet(
    recovery: Recovery?,
    busy: Boolean,
    allow: (ULong) -> Unit,
    dismiss: () -> Unit,
    reserve: ULong? = null,
    height: Int = 0,
) {
    var amount by remember { mutableStateOf<Long?>(null) }
    Sheet("Allow a higher fee", dismiss) {
        if (recovery?.feeCapped == true) {
            Say(allowFeeSays(reserve))
            Say(publishWindowSays(publishWindow(recovery.publishBy, height, LocalBlockSeconds.current)))
            AmountField(amount, { amount = it }, wholeSat = true)
            if (busy) Say("Waiting for the sync under way to finish first.")
            BigButton(
                if (busy) "Allowing…" else "Allow",
                Modifier.fillMaxWidth().testTag("allow-publication-fee-confirm"),
                enabled = !busy && amount != null,
                onClick = { amount?.let { allow(it.toULong()) } },
            )
            TextButton(onClick = dismiss, enabled = !busy, modifier = Modifier.fillMaxWidth()) { Text("Not now") }
        } else {
            Say("Its claim no longer waits for a higher fee.")
            BigButton("Done", Modifier.fillMaxWidth(), onClick = dismiss)
        }
    }
}

/** Cancel only this unsigned attempt, not the contract or the right to try again. */
@Composable
internal fun GiveUpSheet(recovery: Recovery?, busy: Boolean, confirm: () -> Unit, dismiss: () -> Unit) {
    val allowed = recovery?.let { forcing(it, 0).revocable } == true
    Sheet(if (allowed) "Cancel closing?" else "Closing changed", dismiss) {
        if (allowed && recovery != null) {
            Line("Back to wallet", sat(recovery.claimed))
            Line("Notes", digits(recovery.notes.toULong()))
            Say("Stops this attempt and frees what it held back. It does not close the contract or recover anything onchain.")
            Say("You can force close again while the contract allows it. An offline hub still cannot pay you.")
            if (busy) Say("Waiting for the sync under way to finish first: over Tor, this can take a few minutes.")
            BigButton(
                if (busy) "Canceling…" else "Stop this attempt",
                Modifier.fillMaxWidth().testTag("give-up-recovery-confirm"),
                enabled = !busy,
                danger = true,
                onClick = confirm,
            )
            TextButton(onClick = dismiss, enabled = !busy, modifier = Modifier.fillMaxWidth()) { Text("Keep closing") }
        } else {
            Say("This attempt has moved on. It can no longer be canceled here.")
            BigButton("Done", Modifier.fillMaxWidth(), onClick = dismiss)
        }
    }
}

/**
 * What forcing a protection closed does, before it is done: for a hub that
 * stopped answering only, and final once its request is signed. With what
 * its `fees`, once `feesRead`, warn of ([forceFeeWarnings]).
 *
 * Where `trying` (advanced mode, on a test network), what it tries of a
 * dispute: three switches, each off until turned, passed to `force`.
 */
@Composable
internal fun ForceSheet(
    c: Contract,
    held: ULong,
    fees: ForceCloseFees?,
    feesRead: Boolean,
    busy: Boolean,
    error: String?,
    wait: Wait,
    force: (DisputeTrial) -> Unit,
    dismiss: () -> Unit,
    // The most blocks its recovery takes, as signed, once read.
    exitBlocks: UInt? = null,
    // Her notes at other hubs, in sat: a challenge's coin may be paid out of them.
    elsewhere: ULong = 0uL,
    trying: Boolean = false,
) {
    var dispute by rememberSaveable(c.id) { mutableStateOf(false) }
    var overclaim by rememberSaveable(c.id) { mutableStateOf(false) }
    var contestAnyway by rememberSaveable(c.id) { mutableStateOf(false) }
    val claimed = if (held < c.cap) held else c.cap
    val back = exitBlocks?.takeIf { it > 0u }?.let { "within ${span(it.toLong(), LocalBlockSeconds.current)}" }
        ?: "in days"
    Sheet("Force close contract", dismiss) {
        forceSays(name(c.hub), claimed, back, c.reserve).forEach { Say(it) }
        if (feesRead) forceFeeWarnings(fees, elsewhere, c.reserve).forEach { Say(it) }
        Say(FORCE_FINAL)
        if (trying) {
            // Tests of disputes, on a test network only: each loses
            // someone money on purpose.
            Toggle(
                "Ask the hub to dispute",
                dispute,
                sub = "Only a hub built for tests of disputes agrees",
                means = "The hub answers that your claim is owed nothing. Your wallet contests, " +
                    "the hub cannot prove it, and you are paid your claim and the hub's reserve. " +
                    "Stay online until it is over: an answer left uncontested pays you nothing.",
            ) { dispute = it }
            Toggle(
                "Overclaim",
                overclaim,
                sub = "Also claim notes you already spent",
                means = "The hub answers with their spends, and you are paid what your own notes recover. " +
                    "The notes you spent stay spent.",
            ) { overclaim = it }
            Toggle(
                "Contest anyway",
                contestAnyway,
                sub = "Even an answer your wallet finds right",
                means = "The hub must prove its answer onchain, and you are paid what its proof shows.",
            ) { contestAnyway = it }
        }
        Say("After restoring a backup, continue only if no other copy started closing this contract. Otherwise use that copy or a newer backup: starting a different claim can lose the entire payout.")
        BigButton(
            if (busy) "Forcing closed…" else "Force close",
            Modifier.fillMaxWidth().testTag("force-close-confirm"),
            danger = true,
            busy = busy,
        ) {
            val trial = DisputeTrial(dispute && trying, overclaim && trying, contestAnyway && trying)
            force(trial)
        }
        TextButton(onClick = dismiss, enabled = !busy, modifier = Modifier.fillMaxWidth().testTag("force-close-back")) { Text("Back") }
        Waited(wait, leave = true)
        error?.let { Problem(it) }
    }
}

/** Said last before a force close is confirmed: what cannot be undone. */
internal const val FORCE_FINAL = "Once its request is signed, it cannot be canceled, even before it is onchain."

/**
 * What a force close of the contract at `hub` does, before it is confirmed:
 * what leaves her balance (`claimed`, sat) and when it is back (`back`), what
 * pays its fees by the contract's `reserve` (0: none, her onchain coins pay;
 * null: not known, as in a contract older than reserves are told), and what
 * it makes public and asks of her until it is over.
 */
internal fun forceSays(hub: String, claimed: ULong, back: String, reserve: ULong?): List<String> = listOf(
    "Only if $hub stopped answering: while it answers, close with it instead, which pays the same. " +
        "Your ${sat(claimed)} there leave your balance and are claimed onchain, back onchain $back if the hub stays silent.",
    when {
        reserve == 0uL -> "Its fees come from your own onchain coins, as this contract holds no reserve of yours: " +
            "without them it can't be started."
        reserve == null -> "Its fees come from your reserve in the contract if it holds one, and from your own onchain " +
            "coins otherwise: without either it can't be started."
        else -> "Its fees come from your reserve in the contract, your own onchain coins adding to it if need be."
    },
    "It is published on Bitcoin, where anyone can see it, and it runs on deadlines: stay online until it is over, " +
        "as your wallet must answer a wrong proof from the hub in time.",
)

/** Said at a contract with no reserve of hers and no coin on Bitcoin to pay a forced close's fees from. */
internal const val NO_FEE_COINS_SAYS = "Before the hub stops answering: you have no reserve in this contract and no onchain " +
    "coin, and a forced close is paid from your own onchain coins. Add one now, or Licash won't start it."

/**
 * What a forced close of a contract still lacks, if anything, read before it
 * is wanted: no coin for fees where the contract holds no reserve of hers
 * (`reserve` 0; a reserve not known proves nothing), or a coin to keep for a
 * challenge's fee (`fees`). Null where all is read and ready, or not read.
 */
internal fun forceReadiness(reserve: ULong?, fees: ForceCloseFees?, coins: List<SendableCoin>?): String? {
    if (reserve == 0uL && coins != null && coins.isEmpty()) return NO_FEE_COINS_SAYS
    return fees?.challengeShortfall?.let {
        "Keep a coin of at least ${sat(it)} onchain besides your others: should the hub prove falsely during a " +
            "forced close, your challenge's fee comes from it."
    }
}

/**
 * Whether a close with the hub that failed with `error` (as told to her) is
 * offered the forced close instead: not for the refusals that say to wait or
 * that the contract is too near its end, which a silent hub does not cause.
 */
internal fun offersForce(error: String?): Boolean =
    error == HUB_UNREACHABLE || error.equals("The hub did not answer", ignoreCase = true)

/**
 * What to warn of before forcing a protection closed, of its [fees] as
 * checked: that they could not be, if null (not connected to Bitcoin, or not
 * read). Warnings only: forcing the close is hers to choose. A coin for a
 * challenge is paid out of her notes `elsewhere` (at other hubs, in sat) only
 * if they hold it: those at the hub closed leave her balance. `reserve` is
 * the contract's own (0: none, her onchain coins pay the claim; null: not known).
 */
internal fun forceFeeWarnings(fees: ForceCloseFees?, elsewhere: ULong = 0uL, reserve: ULong? = null): List<String> {
    if (fees == null) return listOf("Fees could not be checked now.")
    val warnings = mutableListOf<String>()
    val least = fees.minimumRate?.let(::feeRate)
    val hour = fees.hourRate?.let(::feeRate)
    val claim = feeRate(fees.publicationRate)
    val none = reserve == 0uL
    when (fees.publication) {
        FeeCheck.INSUFFICIENT -> warnings += if (none) {
            "Fees are high now: the claim is paid from your onchain coins, at up to $claim, below the least " +
                "the network takes ($least). It waits for fees to fall or for you to add coins."
        } else {
            "Fees are high now: your reserve pays the claim up to $claim, below the least the network takes " +
                "($least). It waits for fees to fall, unless coins of yours onchain add to it."
        }
        FeeCheck.TIGHT -> warnings += if (none) {
            "Fees are high now: the claim is paid from your onchain coins, at up to $claim, below the $hour " +
                "to confirm within the hour. It may confirm slowly."
        } else {
            "Fees are high now: your reserve pays the claim up to $claim, below the $hour to confirm within " +
                "the hour. It may confirm slowly, unless coins of yours onchain add to it."
        }
        FeeCheck.UNCHECKED -> warnings += if (none) {
            "Network fees could not be checked now: the claim is paid from your onchain coins, at up to $claim."
        } else {
            "Network fees could not be checked now: your reserve pays the claim up to $claim."
        }
        FeeCheck.ENOUGH -> {}
    }
    val challenge = feeRate(fees.challengeRate)
    when (fees.challenge) {
        FeeCheck.INSUFFICIENT -> warnings += "Should the hub prove falsely, a challenge paid from your largest " +
            "coin pays up to $challenge, below the least the network takes now ($least)."
        FeeCheck.TIGHT -> warnings += "Should the hub prove falsely, a challenge paid from your largest coin " +
            "pays up to $challenge, below the $hour to confirm within the hour now."
        FeeCheck.UNCHECKED, FeeCheck.ENOUGH -> {}
    }
    fees.challengeShortfall?.let {
        val without = if (elsewhere >= it) {
            "Without it, money of yours at other hubs is cashed out for it while you are online, " +
                "else a challenge pays what your coins hold, and may come too late."
        } else {
            "Without it, a challenge pays what your coins hold, and may come too late."
        }
        warnings += "Keep a coin of at least ${sat(it)} onchain besides your others first: should the hub " +
            "prove falsely, your challenge's fee comes from it, set aside until the close is over. $without"
    }
    return warnings
}

/** A fee rate, in sat/vB: whole, or to a tenth. */
internal fun feeRate(rate: Double): String =
    if (rate == Math.floor(rate)) "${rate.toLong()} sat/vB" else String.format(java.util.Locale.US, "%.1f sat/vB", rate)

/**
 * Whether a force close offers to try a dispute ([ForceSheet]'s `trying`):
 * in advanced mode, on a test network. Never on Bitcoin's, where each loses
 * someone money for nothing.
 */
internal fun triesDisputes(developer: Boolean, network: Network): Boolean =
    developer && network != Network.BITCOIN

/**
 * That a protection is worth nothing, under the mock authority, said where
 * one shows and before one is paid for. A genuine one this app recovers
 * from by itself: the hub proves, the holder only checks.
 */
@Composable
internal fun Worth(mock: Boolean) {
    if (!mock) return
    Text(
        MOCK,
        modifier = Modifier.padding(bottom = 8.dp).testTag("worth"),
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.error,
    )
}

/**
 * What a hub of one contract asks of the coin that pays for it besides its
 * price, when the coin is cashed out to pay it: her part of the contract,
 * which the hub issues back to her as notes.
 */
internal const val FIXED_PART = 1_000uL

/** How long opening a contract is said to take before its own pace says more: the core's first estimate, `FIRST_GUESS`. */
internal const val SETUP_TAKES = "About 15 min"

/** What opening a contract is said to take and upload to the hub, before it is confirmed: `About 15 min · 251 MB upload`, `download` bytes of it. */
internal fun setupSays(download: ULong): String = "$SETUP_TAKES · ${megabytes(download)} upload"

/** What a protection paid for with notes waits for: its coin of `value` sat on Bitcoin. */
internal fun paidWaits(value: ULong): String = "Paid from your balance: set up once its coin of ${sat(value)} is onchain"

/**
 * A protection paid for with notes, before it is paid: a swap provider sends
 * this wallet a coin of its price and her small part for notes at the hub,
 * and protection is set up on that coin once it confirms, as on any. Should
 * it not be, the coin stays hers. What the coin costs on top, and through
 * whom.
 */
@Composable
internal fun PaidSheet(q: PaidContractQuote, hub: String, busy: Boolean, progress: ActionProgress, pay: () -> Unit, dismiss: () -> Unit) {
    // The coin in whole sat, as on Bitcoin, and its fees in msat of notes.
    val total = satToMsat(q.value) + q.payout.feeMsat
    Sheet("Protect at $hub", dismiss) {
        Line("Covers up to", sat(q.cap), tag = "paid-cap")
        Line("Onchain coin bought", sat(q.value), tag = "paid-coin")
        Line("Of it back into your balance", sat(q.funded), tag = "paid-funded")
        Line("Swap fee", msat(q.payout.feeMsat), tag = "paid-fees")
        Line("Swap provider", q.payout.providerName ?: q.payout.provider, tag = "paid-provider")
        Say(
            "Paid from your balance here. The contract opens on the coin once it confirms, and takes " +
                "${SETUP_TAKES.replaceFirstChar { it.lowercase() }}. Should it not be, the coin stays yours.",
        )
        Waited(rememberWait(busy), progress = progress)
        BigButton(
            if (busy) "Paying…" else "Pay ${msat(total)}",
            Modifier.fillMaxWidth().testTag("pay-paid"),
            busy = busy,
        ) { pay() }
    }
}

/** Said in the close sheet: how it pays, and that no swap provider is part of it. */
internal const val CLOSE_NO_SWAP = "The hub pays you onchain itself: no swap is needed."

/** Said in the close sheet while what closing pays is worked out. */
internal const val CLOSE_PREVIEWING = "Working out what closing pays…"

/** Said in the close sheet of a close signed already: asked again, it pays what it did. */
internal const val CLOSE_SIGNED_SAYS = "You signed this close already: asked again, it pays the same."

/** Said when closing first gathers what she holds at the hub into one note of exactly what it pays, for `feeMsat`. */
internal fun closeCombines(feeMsat: ULong): String =
    "Your wallet first gathers what you hold there into exactly this amount, for a ${msat(feeMsat)} fee to the hub, so the hub cannot trace where it came from or link what you keep there to this close."

/** Said when `keptMsat` of what she holds at `hub` is not paid by closing. */
internal fun closeKeeps(keptMsat: ULong, hub: String): String =
    "${msat(keptMsat)} of what you hold there stays at $hub, unprotected, until you cash it out from the hub's page."

/** What closing brings, in a line: `claimed` sat onchain, or what of her reserve (sat; null: not known) alone. */
internal fun closeGets(claimed: ULong, reserve: ULong? = null): String = when {
    claimed > 0uL -> "You get ${sat(claimed)} onchain, in one transaction."
    reserve == null -> "Any reserve of yours in the contract comes back onchain."
    reserve > 0uL -> "You get your reserve of ${sat(reserve)} back onchain."
    else -> "Nothing comes back: you hold nothing there and have no reserve in this contract."
}

/** What closing does, once asked: what the hub pays, what of her reserve returns, what protects no more, when it would end by itself. */
internal fun closeMeans(hub: String, cap: ULong, claimed: ULong, ends: String?, reserve: ULong? = null): String =
    (if (claimed > 0uL) {
        "$hub pays you what you hold there, up to ${sat(cap)}, in one transaction."
    } else {
        "You hold nothing at $hub, so it pays you nothing."
    }) + when {
        reserve == null -> " Any reserve of yours in the contract comes back to you."
        reserve > 0uL -> " Your reserve of ${sat(reserve)} comes back to you."
        else -> " This contract holds no reserve of yours."
    } + " It protects nothing from then on." + (ends?.let { " Otherwise it ends by itself in $it." } ?: "")

/**
 * Closing a protection early with its hub: the hub folds it with you, and
 * what you hold there comes to you on Bitcoin, up to what it covers, with
 * your reserve. Never without what it covers: a protection that ends
 * leaves nothing unclaimed that it could have paid. What is held beyond
 * its cap stays at the hub, unprotected: cashing it out is a separate
 * choice, on the hub's page. What it pays is `preview`, worked out by the
 * core before she is asked (null while it is, or `previewError` if it
 * could not be): closing waits for it. Where it failed for a reason a
 * silent hub may cause ([offersForce]) and the contract still runs,
 * `silent` leads on to the forced close.
 */
@Composable
internal fun EndSheet(
    c: Contract,
    height: Int,
    preview: ClosePreview?,
    previewError: String?,
    busy: Boolean,
    error: String?,
    wait: Wait,
    close: (confirmUnused: Boolean) -> Unit,
    silent: () -> Unit,
    dismiss: () -> Unit,
) {
    val restored = error == RESTORED_CLOSE_SAYS
    val cover = cover(c, height, LocalBlockSeconds.current)
    Sheet("Close contract with ${name(c.hub)}", dismiss) {
        if (preview != null) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    closeGets(preview.claimed, c.reserve),
                    Modifier.weight(1f).testTag("end-gets"),
                    style = MaterialTheme.typography.bodyLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Info(
                    "Closing",
                    closeMeans(name(c.hub), c.cap, preview.claimed, cover.ends, c.reserve),
                    Modifier.testTag("end-info"),
                )
            }
        } else if (previewError == null) {
            Say(CLOSE_PREVIEWING)
        }
        Say(CLOSE_NO_SWAP)
        preview?.consolidationFeeMsat?.let { Say(closeCombines(it)) }
        if (preview != null && preview.keptMsat >= 1000uL) Say(closeKeeps(preview.keptMsat, name(c.hub)))
        if (preview != null && preview.pinned) Say(CLOSE_SIGNED_SAYS)
        Say("Closing ends this contract's protection.")
        val waiting = notesPending(c)
        if (waiting) Say(NOTES_UNRECEIVED)
        if (restored) Say(RESTORED_CLOSE_SAYS)
        BigButton(
            if (busy) "Closing…" else if (restored) "Backup is the only copy: close" else "Close and receive",
            Modifier.fillMaxWidth().testTag(if (restored) "end-close-confirm" else "end-close"),
            busy = busy,
            enabled = !waiting && preview != null,
        ) { close(restored) }
        TextButton(onClick = dismiss, enabled = !busy, modifier = Modifier.fillMaxWidth().testTag("end-back")) { Text("Back") }
        if (cover.on && offersForce(error)) {
            TextButton(onClick = silent, enabled = !busy, modifier = Modifier.fillMaxWidth().testTag("end-hub-silent")) {
                Text("Hub not responding?")
            }
        }
        Waited(wait, leave = true)
        previewError?.let { Problem("Couldn't work out what closing pays: $it") }
        error?.takeIf { !restored }?.let { Problem(it) }
    }
}
