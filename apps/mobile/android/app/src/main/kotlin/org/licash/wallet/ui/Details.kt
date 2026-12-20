package org.licash.wallet.ui

import android.content.ClipData
import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.licash.core.Activity
import org.licash.core.Details
import org.licash.core.Kind
import org.licash.core.LockStep
import org.licash.core.NotesOf
import org.licash.core.Onchain
import org.licash.core.PayoutSteps
import org.licash.core.State
import org.licash.core.activityJson
import org.licash.wallet.AppLog
import org.licash.wallet.Engine
import org.licash.wallet.Ui
import org.licash.wallet.at
import org.licash.wallet.explain
import org.licash.wallet.gained
import org.licash.wallet.host
import org.licash.wallet.key
import org.licash.wallet.msat
import org.licash.wallet.msatGroup
import org.licash.wallet.sat
import org.licash.wallet.satToMsat
import org.licash.wallet.share
import org.licash.wallet.shareDetails
import org.licash.wallet.sharePayment

/** A line of the history on its own: what it cost and where it stands. */
@Composable
fun ActivityDetails(
    engine: Engine,
    ui: Ui,
    shown: Activity,
    open: ((Activity) -> Unit)? = null,
    // A bearer note waiting shows its code and may be taken back: opened by its id.
    bearers: ((String) -> Unit)? = null,
    back: () -> Unit,
) {
    val context = LocalContext.current
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    // As it stands now: the history changes while shown.
    val coming = ui.incoming.find { it.id == shown.id }
    val activity = coming ?: ui.history.find { it.id == shown.id && it.kind == shown.kind } ?: shown
    var details by remember { mutableStateOf<Details?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var unopened by remember { mutableStateOf(false) }
    var notes by remember { mutableStateOf<NotesOf?>(null) }
    // Exporting it as JSON, in advanced mode: asked first, what it holds said.
    var exporting by remember { mutableStateOf(false) }
    var exportError by remember { mutableStateOf<String?>(null) }
    var speedingUp by remember { mutableStateOf(false) }
    // A contract's reserve, what of its price is hers as its terms say, and the part of her coin that went into her balance.
    val contract = ui.contracts.find { activity.kind == Kind.CONTRACT && it.id == activity.id }
    LaunchedEffect(activity, ui.scan?.next) {
        engine.details(activity)
            .onSuccess { details = it; error = null }
            .onFailure { error = explain(it) }
        engine.notesOf(activity).onSuccess { notes = it }.onFailure { AppLog.warn("its notes", it) }
    }
    val copy: (String, String) -> Unit = { label, text ->
        scope.launch { clipboard.setClipEntry(ClipEntry(ClipData.newPlainText(label, text))) }
    }
    val tx = when (val d = details) {
        is Details.Moved -> d.payment
        is Details.Coin -> d.tx
        is Details.SentOnchain -> d.tx
        else -> null
    }
    // A payout's claim pays the address: else the provider's coin, as soon
    // as the provider tells of it.
    val txid = tx?.txid ?: (details as? Details.Payout)?.progress?.let { it.claim ?: it.coin }
        ?: (details as? Details.Contract)?.funding
    val view: (String) -> Unit = { link ->
        unopened = false
        runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(link))) }
            .onFailure {
                AppLog.warn("opening $link", it)
                unopened = true
            }
    }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp)) {
        TopBar(title(activity, coming != null), back)
        val sign = when {
            unsigned(activity) -> ""
            paid(activity) -> "−"
            else -> "+"
        }
        Text(
            figureFraction(
                if (costOnly(activity)) refreshCost(activity.feeMsat, activity.state)
                else "$sign${msat(activity.amountMsat)}",
            ),
            modifier = Modifier.padding(horizontal = 4.dp, vertical = 8.dp).testTag("amount"),
            style = Heading,
        )
        Text(
            status(activity, coming != null, details, LocalBlockSeconds.current),
            modifier = Modifier.padding(horizontal = 4.dp).testTag("state"),
            style = MaterialTheme.typography.bodyLarge,
            color = if (activity.state == State.FAILED) {
                MaterialTheme.colorScheme.error
            } else {
                MaterialTheme.colorScheme.onSurfaceVariant
            },
        )
        // What it needs of its owner, never folded away.
        (details as? Details.Payout)?.let { needs(activity, it.progress, ui.developer, LocalBlockSeconds.current) }?.let {
            Text(
                it,
                modifier = Modifier.padding(horizontal = 4.dp, vertical = 4.dp).testTag("needs"),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.tertiary,
            )
        }
        error?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }
        // A coin that was sent: the line of its sending, if the history has it, else its transaction.
        val sentBy = (details as? Details.Coin)?.sentBy
        val sentLine = sentBy?.let { id -> ui.history.find { it.kind == Kind.SENT_ONCHAIN && it.id == id } }
        val sentIn = sentBy?.let { id ->
            val go: (() -> Unit)? = if (sentLine != null && open != null) {
                { open(sentLine) }
            } else {
                engine.explorerLink(id)?.let { link -> { view(link) } }
            }
            SentIn(id, go)
        }
        (details as? Details.Moved)?.let { MoveTimeline(activity, it) }
        Summary(activity, details, tx, ui.developer, txid?.let { engine.explorerLink(it) }?.let { { view(it) } }, ui.contacts[activity.key], contract?.reserve, contract?.funded?.takeIf { it > 0uL }, notes, sentIn)
        // Who paid, as they proved to this wallet alone: a contact, or one to keep.
        activity.from?.takeIf { activity.kind == Kind.RECEIVED }?.let { SaveContact(engine, it, payer = true) }
        // Its signed receipt, if it has one: accept what waits, hand over the offer, show the receipt.
        ReceiptDetail(engine, rememberReceiptFeed(engine, sync = false), activity.id, leave = back)
        // A bearer note waiting: where its code is, and where to take it back.
        if (activity.kind == Kind.BEARER && activity.state == State.PENDING && bearers != null) {
            Group("") {
                Entry("Show or take back", tag = "bearer-show", onClick = { bearers(activity.detail) })
            }
        }
        // A payment made, done: its file to hand again, should its payee not have it.
        if (activity.kind == Kind.SENT && activity.state == State.DONE) {
            Spacer(Modifier.height(16.dp))
            BigButton("Hand over again", Modifier.fillMaxWidth().testTag("hand-over"), quiet = true) {
                scope.launch {
                    engine.handover(activity.id)
                        .onSuccess { context.startActivity(sharePayment(context, it)) }
                        .onFailure { error = explain(it) }
                }
            }
        }
        // In no block yet: its cost shown first, then made again at that fee, if confirmed.
        if (speedUpOffered(activity, details)) {
            Spacer(Modifier.height(16.dp))
            BigButton(SPEED_UP, Modifier.fillMaxWidth().testTag("speed-up-open"), quiet = true) { speedingUp = true }
        }
        if (unopened) {
            Text(
                "No app here opens web links.",
                color = MaterialTheme.colorScheme.error,
                style = MaterialTheme.typography.bodySmall,
            )
        }
        val payout = details as? Details.Payout
        // How its notes moved: for those who asked to see notes.
        val flow = notes?.takeIf { ui.developer }?.let(::flowOf)
        if (payout != null || flow != null || ui.developer) {
            Spacer(Modifier.height(8.dp))
            More(modifier = Modifier.testTag("more")) {
                payout?.let { PayoutTimeline(activity, it, ui.developer, engine::explorerLink, view) }
                flow?.let { Group("") { NotesFlow(activity, it) } }
                if (ui.developer) {
                    Technical(activity, details, ui.chain.height, copy)
                    Group("") {
                        Entry("Export as JSON", sub = "Everything known of it, for debugging", tag = "export-details") {
                            exportError = null
                            exporting = true
                        }
                    }
                }
            }
        }
        Spacer(Modifier.height(48.dp))
    }
    if (speedingUp) {
        // A send's line is a new one once sped up: this page is of the old.
        SpeedUpSheet(engine, activity.id, dismiss = { speedingUp = false }, done = { speedingUp = false; back() })
    }
    if (exporting) {
        Sheet("Export as JSON", dismiss = { exporting = false }) {
            Say(EXPORT_DETAILS_MEANS)
            BigButton("Export", Modifier.fillMaxWidth().testTag("export-details-confirm")) {
                val json = activityJson(activity, details, notes)
                runCatching { context.startActivity(shareDetails(context, json, exportName(activity))) }
                    .onSuccess { exporting = false }
                    .onFailure {
                        AppLog.warn("exporting a payment's details", it)
                        exportError = "Could not export it: ${it.message ?: it.javaClass.simpleName}"
                    }
            }
            exportError?.let { Problem(it) }
        }
    }
}

/** What exporting a line of the history as JSON shares, said before it is. */
internal const val EXPORT_DETAILS_MEANS =
    "For debugging. It holds this payment's ids, amounts, hubs and notes, and its invoice, address " +
        "and payer if any. Whoever gets it can tell it is yours, and its hub could tell which of your " +
        "later payments spend these notes. Share it only with someone you trust."

/** The file a line of the history is exported to, without its extension: `licash-sent-1a2b3c4d`. */
internal fun exportName(activity: Activity): String =
    "licash-${activity.kind.name.lowercase()}-${activity.id.filter { it.isLetterOrDigit() }.take(8)}"

internal fun title(activity: Activity, coming: Boolean): String = when {
    coming && activity.kind != Kind.CLOSED -> "Arriving"
    else -> when (activity.kind) {
        Kind.SENT -> "Sent"
        Kind.RECEIVED -> "Received"
        Kind.MOVED -> "From onchain"
        Kind.FUNDED -> "From onchain"
        Kind.ONCHAIN -> "Onchain"
        Kind.LIGHTNING -> "Paid over Lightning"
        Kind.INVOICE -> "Received over Lightning"
        Kind.PAYOUT -> "Sent onchain"
        Kind.SENT_ONCHAIN -> "Sent onchain"
        Kind.CONTRACT -> "Contract"
        Kind.SWAP -> "Moved"
        Kind.REFRESHED -> "Refreshing your balance"
        Kind.HUB_BACKUP -> "Hub backup"
        Kind.SENT_TO_SELF -> "Paid to yourself"
        Kind.CLOSED -> "Contract closed"
        Kind.DUST_DONATION -> "Dust donation"
        Kind.BEARER -> if (activity.state == State.PENDING) "Bearer note, waiting" else "Bearer note"
    }
}

/** Whether it paid out, rather than in. */
internal fun paid(activity: Activity): Boolean =
    activity.kind == Kind.SENT || activity.kind == Kind.LIGHTNING || activity.kind == Kind.PAYOUT || activity.kind == Kind.SENT_ONCHAIN ||
        activity.kind == Kind.CONTRACT || activity.kind == Kind.REFRESHED || activity.kind == Kind.HUB_BACKUP || activity.kind == Kind.BEARER ||
        activity.kind == Kind.SENT_TO_SELF || activity.kind == Kind.DUST_DONATION

/** Whether it costs its fee and pays nothing away: it shows that cost, not an amount. */
internal fun costOnly(activity: Activity): Boolean = activity.kind == Kind.REFRESHED || activity.kind == Kind.HUB_BACKUP || activity.kind == Kind.SENT_TO_SELF

/** What a wait for a block is, said the same way wherever one shows. */
private fun confirming(blockSecs: UInt): String = "Confirming, about ${span(1, blockSecs)}"

/**
 * Where it stands, in a few words: what a newcomer asks of a payment, not
 * how it is made. Never a block's height, nor who makes it happen.
 */
internal fun status(
    activity: Activity,
    coming: Boolean,
    details: Details?,
    blockSecs: UInt = BITCOIN_BLOCK_SECONDS,
): String = when {
    coming -> confirming(blockSecs)
    activity.state == State.FAILED && details is Details.Payout -> when (details.progress.lock) {
        LockStep.LOCKED -> "${activity.detail}. Your money comes back by itself."
        LockStep.REFUSED -> "${activity.detail}. Your money stays set aside until it is recovered."
        else -> "${activity.detail}. Nothing was taken."
    }
    activity.state == State.FAILED && details is Details.Swap -> when (details.lock) {
        null -> "${activity.detail}. Nothing was taken."
        else -> "${activity.detail}. Your money comes back by itself."
    }
    // Given up short of signing its funding: nothing paid.
    activity.state == State.FAILED && details is Details.Contract && details.funding == null ->
        "${activity.detail}. Nothing was taken."
    activity.state == State.FAILED && details is Details.Moved -> failedMove(details, blockSecs)
    activity.state == State.FAILED -> activity.detail
    // A swap provider declined or failed it: its lock returns the sats once expired.
    activity.state == State.PENDING && details is Details.Lightning && details.failure != null -> notPaid(details.refundBlocks, blockSecs)
    else -> when (details) {
        is Details.Payout -> when {
            activity.state == State.DONE -> "Arrived"
            details.progress.claim != null -> "Sent. ${confirming(blockSecs)}"
            else -> "On its way"
        }
        is Details.Swap -> if (activity.state == State.DONE) "Done" else "Moving"
        is Details.SentOnchain -> if (activity.state == State.DONE) "Arrived" else "Sent. ${confirming(blockSecs)}"
        is Details.Moved -> moving(activity, details, blockSecs)
        is Details.Coin -> when {
            details.sentBy != null -> "Sent onchain"
            details.moving != null -> "Being added to your balance"
            details.contract -> "Spent on a contract"
            else -> "Yours, onchain"
        }
        is Details.Invoice -> if (activity.state == State.DONE) "In your balance" else "Paid, arriving"
        is Details.Contract -> when {
            activity.state == State.DONE -> "Set up"
            details.funding == null -> "Being set up"
            else -> confirming(blockSecs)
        }
        else -> when {
            activity.state == State.PENDING -> "Under way"
            activity.kind == Kind.DUST_DONATION -> "Donated"
            paid(activity) -> "Paid"
            else -> "Received"
        }
    }
}

/** Where a failed move stands: what came back, or when its coin does ([statusOf] of the view). */
internal fun failedMove(move: Details.Moved, blockSecs: UInt): String {
    val back = move.cameBack
    if (back != null) {
        val spent = (move.pays ?: back) + (move.payment?.fee ?: 0uL)
        val lost = if (spent > back) spent - back else 0uL
        return "Came back: ${sat(back)}" + if (lost > 0uL) " (${sat(lost)} in network fees)" else ""
    }
    val blocks = move.refundBlocks
    return when {
        move.payment == null -> "Not added. Nothing was taken."
        move.refund != null || blocks == null || blocks == 0u -> "Not added. Your money comes back by itself."
        else -> "Not added. Your money comes back by itself in about ${span(blocks.toLong(), blockSecs)}."
    }
}

/** Whether a line shows no sign before its amount: a swap moves its own money, a move that failed added none. */
internal fun unsigned(activity: Activity): Boolean =
    activity.kind == Kind.SWAP || (activity.kind == Kind.MOVED && activity.state == State.FAILED)

/** Where bitcoin coming into the balance stands: the blocks its hub waits for, as time. */
private fun moving(activity: Activity, move: Details.Moved, blockSecs: UInt): String {
    if (activity.state == State.DONE) return "In your balance"
    val paid = move.payment ?: return "Waiting for its payment"
    val depth = (move.depth ?: 1u).toInt()
    val left = depth - paid.confirmations.toInt()
    return when {
        left > 0 -> "Confirming, about ${span(left.toLong(), blockSecs)}"
        move.waiting -> "Waiting on the hub"
        else -> "Almost there"
    }
}

/** A step of a coin moving to Licash, as the timeline draws it. */
internal data class MoveStep(val mark: Mark, val title: String, val detail: String?, val tag: String)

/**
 * The steps of bitcoin moving into the balance, from what the wallet knows
 * of it: its coin's transaction seen, confirmed as many blocks as the hub
 * or provider waits for, then added. `state` failed: the last step says so,
 * told given back if its coin was returned onchain (`refund`).
 */
internal fun moveSteps(state: State, move: Details.Moved): List<MoveStep> {
    val failed = state == State.FAILED
    val done = state == State.DONE
    val paid = move.payment
    val depth = move.depth?.toInt()
    val seen = paid?.confirmations?.toInt() ?: 0
    val confirmed = done || (paid != null && seen >= (depth ?: 1))
    val sent = MoveStep(
        mark = when {
            paid != null || done -> Mark.DONE
            failed -> Mark.FAILED
            else -> Mark.NOW
        },
        title = if (paid != null || done) "Coin sent" else "Sending the coin",
        detail = if (paid == null && !done && !failed) "Waiting for its transaction" else null,
        tag = "step sent",
    )
    val confirming = MoveStep(
        mark = when {
            confirmed -> Mark.DONE
            failed || paid == null -> Mark.NEXT
            else -> Mark.NOW
        },
        title = "Confirmed",
        detail = if (!confirmed && paid != null && !failed && depth != null) "$seen of $depth" else null,
        tag = "step confirmed",
    )
    val added = MoveStep(
        mark = when {
            done -> Mark.DONE
            failed -> Mark.FAILED
            !confirmed -> Mark.NEXT
            else -> Mark.NOW
        },
        title = when {
            done -> "Added to your balance"
            failed && move.refund != null -> "Given back onchain"
            failed -> "Not added"
            else -> "Adding to your balance"
        },
        detail = null,
        tag = "step added",
    )
    return listOf(sent, confirming, added)
}

/** Bitcoin moving to Licash, step by step: the same timeline as a cash-out's ([PayoutTimeline]). */
@Composable
private fun MoveTimeline(activity: Activity, move: Details.Moved) {
    val steps = moveSteps(activity.state, move)
    Group("") {
        steps.forEachIndexed { i, step ->
            Step(step.mark, step.title, step.detail, last = i == steps.lastIndex, tag = step.tag)
        }
    }
}

/**
 * What a payout under way needs of its owner, if anything: the app open
 * before its time runs out, this phone finishing it. In advanced mode,
 * the block it runs out at too.
 */
internal fun needs(
    activity: Activity,
    p: PayoutSteps,
    developer: Boolean,
    blockSecs: UInt = BITCOIN_BLOCK_SECONDS,
): String? {
    val by = p.claimBy ?: return null
    if (activity.state != State.PENDING || p.claim != null) return null
    val block = if (developer) " (block $by)" else ""
    return when {
        p.tip == 0u -> "Keep the app open to finish it$block"
        p.tip > by -> "Too late to finish$block: your money comes back by itself"
        else -> "Open the app within ${span((by - p.tip).toLong(), blockSecs)} to finish it$block"
    }
}

/** What a payout done paid less than it was quoted, in msat; none unless its settlement is known. */
internal fun payoutShortfall(activity: Activity, p: Details.Payout): ULong {
    val quoted = satToMsat(p.quotedAmount)
    return if (activity.state == State.DONE && p.settlementKnown && activity.amountMsat < quoted) quoted - activity.amountMsat else 0uL
}

/**
 * What a payout done says of its figures: that the miners' rise cut what
 * arrived below its quote, or that they are the quote, its actual unknown.
 * Nothing of one pending or failed, nor of one paid as quoted.
 */
internal fun payoutSettlement(activity: Activity, p: Details.Payout): String? {
    if (activity.state != State.DONE) return null
    if (!p.settlementKnown) return "Amount and fee are as quoted. What arrived and its network fee were not recorded."
    val short = payoutShortfall(activity, p)
    return when {
        short == 0uL -> null
        p.claimFee > p.quotedClaimFee ->
            "Bitcoin network fees rose after the quote: sending it cost ${sat(p.claimFee)} instead of " +
                "${sat(p.quotedClaimFee)}, so ${msat(short)} less arrived."
        else -> "${msat(short)} less arrived than quoted."
    }
}

/** The confirmations of a transaction in block `height`, at `tip`. */
private fun depthOf(height: UInt?, tip: UInt): Int =
    height?.let { if (tip >= it) (tip - it + 1u).toInt() else 0 } ?: 0

/**
 * Each step of a payout: its notes locked for the provider, the provider's
 * coin sent and confirmed, the coin claimed paying the address, and that
 * confirmed. Named plainly, how each is made told in advanced mode only.
 * A transaction known links to the block explorer.
 */
@Composable
private fun PayoutTimeline(
    activity: Activity,
    payout: Details.Payout,
    developer: Boolean,
    link: (String) -> String?,
    open: (String) -> Unit,
) {
    val p = payout.progress
    val blockSecs = LocalBlockSeconds.current
    // Read once: a record's fields are mutable, so not smart cast.
    val coin = p.coin
    val coinHeight = p.coinHeight
    val claim = p.claim
    val claimHeight = p.claimHeight
    val failed = activity.state == State.FAILED
    val done = activity.state == State.DONE
    val view = { txid: String? ->
        txid?.let(link)?.let { url -> "View" to { open(url) } }
    }
    val coinDepth = depthOf(coinHeight, p.tip)
    val coinConfirmed = claim != null || (coinHeight != null && coinDepth >= p.depth.toInt())
    val hub = host(payout.hub)
    // How it is made, step by step, is for advanced mode: else, that it is.
    fun said(detail: String?): String? = detail.takeIf { developer }
    Group("") {
        val (lockMark, lockDetail) = when (p.lock) {
            null -> (if (failed) Mark.FAILED else Mark.NOW) to "Locking them at $hub"
            LockStep.REQUESTED -> (if (failed) Mark.FAILED else Mark.NOW) to "Waiting for $hub to certify the lock"
            LockStep.LOCKED -> Mark.DONE to "At $hub. The provider gets them only once you claim its coin; " +
                "else they come back to you after block ${p.lockExpiry}."
            LockStep.PAID -> Mark.DONE to "Paid to the provider at $hub"
            LockStep.REFUNDED -> Mark.FAILED to "Given back to you at $hub"
            LockStep.ABANDONED -> Mark.FAILED to "Never made: your notes stayed yours"
            LockStep.REFUSED -> Mark.FAILED to "Refused by $hub; funds stay reserved until recovered"
            LockStep.VOIDED -> Mark.FAILED to "Refused by $hub; refunded"
        }
        Step(lockMark, "Set aside", said(lockDetail), tag = "step locked")
        Step(
            mark = when {
                coin != null -> Mark.DONE
                !failed && p.lock == LockStep.LOCKED -> Mark.NOW
                else -> Mark.NEXT
            },
            title = "Coin ready onchain",
            detail = said(
                coin?.let { id ->
                    "Transaction ${short(id)}" + (p.timeout?.let { ", yours to claim before block $it" } ?: "")
                },
            ),
            action = view(coin),
            tag = "step coin",
        )
        Step(
            mark = when {
                coinConfirmed -> Mark.DONE
                failed || coin == null -> Mark.NEXT
                else -> Mark.NOW
            },
            title = "Confirmed",
            detail = when {
                coinConfirmed -> said(coinHeight?.let { "In block $it" })
                coinHeight != null -> said("$coinDepth of ${p.depth} confirmations")
                coin != null && !failed -> "About ${span(1, blockSecs)}"
                else -> null
            },
            tag = "step coin-confirmed",
        )
        Step(
            mark = when {
                claim != null -> Mark.DONE
                failed || !coinConfirmed -> Mark.NEXT
                else -> Mark.NOW
            },
            title = "Sent to the address",
            detail = said(
                when {
                    claim != null -> "Transaction ${short(claim)}, broadcast by this phone"
                    coinConfirmed && !failed -> "Claiming it"
                    else -> null
                },
            ),
            action = view(claim),
            tag = "step claimed",
        )
        Step(
            mark = when {
                done -> Mark.DONE
                failed || claim == null -> Mark.NEXT
                else -> Mark.NOW
            },
            title = "Arrived",
            detail = when {
                done -> said(claimHeight?.let { "In block $it" })
                claimHeight != null -> said("${depthOf(claimHeight, p.tip)} of ${p.depth} confirmations")
                claim != null && !failed -> "About ${span(1, blockSecs)}"
                else -> null
            },
            last = true,
            tag = "step arrived",
        )
    }
}

/**
 * What it cost, where it went or came from, and when: its amount is above.
 * Who made it happen is for advanced mode; `view` shows it on Bitcoin,
 * if it is there.
 */
@Composable
private fun Summary(
    activity: Activity,
    details: Details?,
    tx: Onchain?,
    developer: Boolean,
    view: (() -> Unit)?,
    contact: String? = null,
    reserve: ULong? = null,
    into: ULong? = null,
    notes: NotesOf? = null,
    sentIn: SentIn? = null,
) {
    val failed = activity.state == State.FAILED
    Group("") {
        // What it cost on top, and what it came to: nothing of one that failed.
        val costs = @Composable { breakdown: FeeBreakdown, label: String ->
            if (!failed) {
                // The fee and the total, read against each other: to the same decimals.
                val (fee, total) = msatGroup(listOf(activity.feeMsat, activity.amountMsat + activity.feeMsat))
                FeeLine(label, activity.feeMsat, activity.amountMsat, value = if (activity.feeMsat == 0uL) "None" else fee, breakdown = breakdown)
                if (activity.feeMsat > 0uL) Line("Total", total, tag = "total")
            }
        }
        // A contract's money back, a coin on Bitcoin: from where, not from whom.
        if (activity.kind == Kind.CLOSED) {
            Line("From", "Contract at ${name(activity.detail)}", tag = "closed-from")
            Line("To", "Onchain", tag = "closed-to")
        } else if (activity.kind == Kind.DUST_DONATION) {
            costs(recordedFee(activity.amountMsat, activity.feeMsat), "Fee")
            Line("To", name((details as? Details.Notes)?.hub ?: activity.detail), tag = "donated-to")
        } else when (details) {
            is Details.Moved -> {
                // Taken by a swap provider, or by the hub itself before hubs left that to providers.
                val (who, tag) = if (details.provider != null) "Provider" to "fee-provider" else "Hub" to "fee-hub"
                FeeLine("$who fee", activity.feeMsat, activity.amountMsat, tag = tag, value = msat(activity.feeMsat), breakdown = recordedFee(activity.amountMsat, activity.feeMsat, listOf(who to activity.feeMsat)))
                details.payment?.fee?.let(::satToMsat)?.let {
                    FeeLine("Network fee", it, activity.amountMsat, tag = "fee-network", value = msat(it), breakdown = FeeBreakdown(activity.amountMsat, it, listOf("Bitcoin network" to it), explanation = "Fee of the full funding transaction. It is not a per-deposit allocation or a hub fee."))
                }
                Line("At", name(details.hub))
                details.provider?.let { Line("Through", host(it), tag = "through") }
            }
            is Details.Coin -> {
                Line("From", if (details.change) "Your own change" else "Onchain")
                sentIn?.let { Entry("Sent in", sub = short(it.txid), tag = "sent-in", onClick = it.go) }
            }
            // A coin sent whole: what the miners took, with its share of the coin, and where it went.
            is Details.SentOnchain -> {
                Line("To", short(details.to), tag = "to")
                val coin = activity.amountMsat + activity.feeMsat
                FeeLine("Network fee", activity.feeMsat, coin, tag = "fee-network", value = msat(activity.feeMsat), breakdown = recordedFee(coin, activity.feeMsat))
            }
            is Details.Lightning -> {
                if (failed) {
                    FeeLine("Refund fee", activity.feeMsat, activity.amountMsat, value = msat(activity.feeMsat), breakdown = recordedFee(activity.amountMsat, activity.feeMsat))
                } else {
                    costs(recordedFee(activity.amountMsat, activity.feeMsat), "Fee")
                }
                activity.to?.let { Line("To", it, tag = "to") }
                Line("From", name(details.hub))
                Line("Through", host(details.provider), tag = "through")
            }
            is Details.Payout -> {
                val asQuoted = activity.state == State.DONE && !details.settlementKnown
                costs(
                    payoutFee(activity.amountMsat, activity.feeMsat, details.lockFeeMsat, details.providerFeeMsat, satToMsat(details.claimFee), quoted = asQuoted),
                    if (asQuoted) "Fee, as quoted" else "Fee",
                )
                if (payoutShortfall(activity, details) > 0uL) Line("Quoted", sat(details.quotedAmount), tag = "payout-quoted")
                payoutSettlement(activity, details)?.let { Say(it) }
                Line("To", short(details.address), tag = "to")
                Line("From", name(details.hub))
                if (developer) Line("Through", host(details.provider))
            }
            is Details.Invoice -> {
                details.asksMsat?.takeIf { it > activity.amountMsat }?.let {
                    FeeLine("Fee", it - activity.amountMsat, activity.amountMsat, value = msat(it - activity.amountMsat), breakdown = recordedFee(activity.amountMsat, it - activity.amountMsat))
                }
                Line("At", name(details.hub))
            }
            // Its amount above is what it cost: its reserve stays hers, and her part of the coin is in her balance.
            is Details.Contract -> {
                // None of hers held back: no line for it, as on the contract's own page.
                reserve?.takeIf { it > 0uL }?.let { Line("Reserve, stays yours", sat(it), tag = "contract-reserve") }
                into?.let { Line("Into your balance", sat(it), tag = "contract-into") }
                Line("Paid from", "Onchain", tag = "paid-from")
                Line("At", name(details.hub), tag = "at")
            }
            is Details.Swap -> {
                costs(swapFee(activity.amountMsat, activity.feeMsat, details.lockFeeMsat, details.providerFeeMsat), "Fee")
                Line("From", name(details.from))
                Line("To", name(details.to))
                if (developer) Line("Through", host(details.provider))
            }
            else -> if (activity.kind == Kind.SENT || activity.kind == Kind.BEARER || activity.kind == Kind.SENT_TO_SELF) {
                costs(recordedFee(activity.amountMsat, activity.feeMsat), "Fee")
                (details as? Details.Notes)?.let { Line("From", name(it.hub)) }
            } else {
                // A note taken: its amount as it was, less what taking it cost.
                if (activity.kind == Kind.RECEIVED && !failed && activity.feeMsat > 0uL) {
                    val (fee, gained) = msatGroup(listOf(activity.feeMsat, activity.gained))
                    FeeLine("Fee", activity.feeMsat, activity.amountMsat, value = fee, breakdown = recordedFee(activity.amountMsat, activity.feeMsat))
                    Line("Added to your balance", gained, tag = "gained")
                }
                (details as? Details.Notes)?.let { Line("At", name(it.hub)) }
                if (activity.kind == Kind.REFRESHED || activity.kind == Kind.HUB_BACKUP) {
                    // How many went in and how many it keeps, not to count them.
                    if (developer && !failed) {
                        notes?.let(::refreshedNotes)?.let { Line("Notes", it, tag = "refreshed-notes") }
                    }
                    Say(
                        if (activity.kind == Kind.REFRESHED) {
                            "Notes their hub knew the amount of, paid to this wallet again so that the hub no longer knows it."
                        } else {
                            "The price this hub asks to keep part of this wallet's encrypted backup, which only the recovery words open, and its fee for the payment."
                        },
                    )
                }
            }
        }
        // Whom it was paid to: a contact. Who paid is said below, as proved.
        contact?.takeIf { activity.kind == Kind.SENT }?.let { Line("To", it, tag = "contact") }
        val noted = activity.kind == Kind.SENT || activity.kind == Kind.RECEIVED
        activity.memo?.let { Line(if (noted) "Note" else "Memo", it, tag = "memo") }
        activity.code?.let {
            Line("To", it, tag = "code")
            if (activity.feeMsat > 0uL) FeeLine("Fee to move it to your balance", activity.feeMsat, activity.amountMsat)
        }
        if (developer) tx?.let { Line("Confirmations", confirmations(it, details)) }
        activity.at?.let { Line("Date", at(it), tag = "date") }
        view?.let {
            Divider()
            Entry("View onchain", modifier = Modifier.testTag("explorer"), onClick = it)
        }
    }
}

/** Where a coin that was sent went: the transaction of its sending, opened by `go` if anywhere. */
private class SentIn(val txid: String, val go: (() -> Unit)?)

/** A long address, its ends shown. */
internal fun short(address: String): String =
    if (address.length <= 20) address else address.take(10) + "…" + address.takeLast(8)

private fun confirmations(tx: Onchain, details: Details?): String {
    val depth = (details as? Details.Moved)?.depth
    return when {
        depth != null && tx.confirmations < depth -> "${tx.confirmations} of $depth"
        else -> "${tx.confirmations}"
    }
}

/**
 * Everything known of it, in advanced mode: a tap copies a value. Each
 * timelock as its block, about when it comes and how long until then,
 * from the light client's `tip` ([atBlock]).
 */
@Composable
private fun Technical(activity: Activity, details: Details?, tip: Int, copy: (String, String) -> Unit) {
    val blockSecs = LocalBlockSeconds.current
    val now = System.currentTimeMillis() / 1000
    // Copied as its number.
    val lock: @Composable (String, UInt) -> Unit = { label, height ->
        Fact(label, atBlock(height, tip, blockSecs, now), copy, "$height")
    }
    Group("Advanced") {
        when (details) {
            is Details.Notes -> {
                Fact("Payment", activity.id, copy)
                Fact("Hub", details.hub, copy)
            }
            is Details.Moved -> {
                Fact("Deposit hash", details.hash, copy)
                Fact("Hub", details.hub, copy)
                details.address?.let { Fact("Address", it, copy) }
                details.pays?.let { Fact("Pays", sat(it), copy, "$it") }
                details.payment?.let { Transaction(it, copy) }
                details.depth?.let { Fact("Confirmations needed", "$it", copy) }
                details.fundBy?.let { lock("Confirmed by block", it) }
                details.timeout?.let { lock("Refundable after block", it) }
                details.refund?.let { Fact("Refund", it, copy) }
            }
            is Details.Coin -> {
                Transaction(details.tx, copy)
                Fact("Output", "${details.vout}", copy)
                if (details.change) Fact("Change", "of a payment of this wallet's", copy)
                details.moving?.let { Fact("Spent by", it, copy) }
            }
            is Details.Lightning -> {
                Fact("Lock", activity.id, copy)
                Fact("Hub", details.hub, copy)
                Fact("Invoice", details.invoice, copy)
                details.preimage?.let { Fact("Preimage", it, copy) }
                details.failure?.let { Fact("Failure", it, copy) }
                Fact("Provider", details.provider, copy)
                details.expiry?.let { lock("Lock expires, your notes back if unpaid", it) }
            }
            is Details.SentOnchain -> {
                Fact("Address", details.to, copy)
                Transaction(details.tx, copy)
            }
            is Details.Payout -> {
                Fact("Payout hash", activity.id, copy)
                Fact("Address", details.address, copy)
                Fact("Hub", details.hub, copy)
                Fact("Provider", details.provider, copy)
                val p = details.progress
                p.coin?.let { Fact("Provider's coin", it, copy) }
                p.coinHeight?.let { Fact("Its block", "$it", copy) }
                p.claim?.let { Fact("Claim", it, copy) }
                p.claimHeight?.let { Fact("The claim's block", "$it", copy) }
                p.lock?.let { Fact("Lock", it.name.lowercase(), copy) }
                p.lockExpiry?.let { lock("Lock refunded from block", it) }
                p.timeout?.let { lock("Provider takes its coin back from block", it) }
                p.claimBy?.let { lock("Claimed by block", it) }
                Fact("Confirmations needed", "${p.depth}", copy)
                details.failure?.let { Fact("Failure", it, copy) }
            }
            is Details.Invoice -> {
                Fact("Payment hash", activity.id, copy)
                Fact("Hub", details.hub, copy)
                details.invoice?.let { Fact("Invoice", it, copy) }
                details.failure?.let { Fact("Failure", it, copy) }
            }
            is Details.Contract -> {
                Fact("Contract", activity.id, copy)
                Fact("Hub", details.hub, copy)
                details.funding?.let { Fact("Funding", it, copy) }
            }
            is Details.Swap -> {
                Fact("Swap hash", activity.id, copy)
                Fact("From", details.from, copy)
                Fact("To", details.to, copy)
                Fact("Provider", details.provider, copy)
                details.lock?.let { Fact("Your lock", it, copy) }
                details.theirs?.let { Fact("The provider's lock", it, copy) }
                details.expiry?.let { lock("Your lock expires, your notes back if it fails", it) }
                details.failure?.let { Fact("Failure", it, copy) }
            }
            null -> Fact("Id", activity.id, copy)
        }
    }
}

@Composable
private fun Transaction(tx: Onchain, copy: (String, String) -> Unit) {
    Fact("Transaction", tx.txid, copy)
    tx.height?.let { Fact("Block", "$it", copy) }
    tx.fee?.let { Fact("Network fee", sat(it), copy, "$it") }
}

/**
 * A long value under its label, whole (an id, an address), copied on a
 * tap. `tag` names the value, for the tests.
 */
@Composable
internal fun Fact(label: String, value: String, copy: (String, String) -> Unit, copied: String = value, tag: String? = null) {
    var done by remember { mutableStateOf(false) }
    LaunchedEffect(done) {
        if (done) {
            delay(COPIED_MS)
            done = false
        }
    }
    Column(
        Modifier.fillMaxWidth().clickable {
            copy(label, copied)
            done = true
        }.padding(vertical = 10.dp),
    ) {
        Text(
            if (done) "$label · Copied" else label,
            style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Text(
            value,
            modifier = if (tag != null) Modifier.testTag(tag) else Modifier,
            style = MaterialTheme.typography.bodyMedium,
            fontFamily = FontFamily.Monospace,
        )
    }
}
