package org.licash.wallet.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.licash.core.Activity
import org.licash.wallet.Engine
import org.licash.wallet.IssuedInvoice
import org.licash.wallet.Merged
import org.licash.wallet.ReceiptLine
import org.licash.wallet.mergedActivity
import org.licash.wallet.receiptNote
import org.licash.core.Kind
import org.licash.core.State
import org.licash.wallet.Ui
import org.licash.wallet.key
import org.licash.wallet.msatGroup

/**
 * Activity: what came in and went out, the newest first, what is on its
 * way before it. A line says what, when and how much; a tap, the rest.
 * Pulled down, it looks for payments now.
 */
@Composable
fun History(engine: Engine, ui: Ui, open: (Activity) -> Unit, bearer: (String) -> Unit, stats: () -> Unit, back: () -> Unit) {
    val now = System.currentTimeMillis() / 1000
    var pending by rememberSaveable { mutableStateOf(false) }
    val lines = lines(ui, pending)
    val said = amountsSaid(ui.incoming + lines)
    // Receipts, each joined to its own line by its stable id, or alone, with the invoices asked: pending first.
    val receipts = rememberReceiptFeed(engine, poll = true)
    val expiry = rememberExpiry(engine)
    val rows = mergedActivity(shown(ui), lines, receipts.lines.orEmpty(), pending, receipts.invoices)
    var receipt by remember { mutableStateOf<ReceiptLine?>(null) }
    var invoice by remember { mutableStateOf<IssuedInvoice?>(null) }
    receipt?.let { line -> ReceiptSheet(engine, line) { receipt = null } }
    invoice?.let { open -> InvoiceSheet(open, expiry) { invoice = null } }
    LaunchedEffect(Unit) { engine.lookIntoBearersOnOpen() }
    PullToLook(engine, Modifier.fillMaxSize()) {
        LazyColumn(Modifier.fillMaxSize().padding(horizontal = 20.dp).testTag("history")) {
            item(key = "top") {
                TopBar("Activity", back) {
                    ReceiptBarActions(engine, receipts)
                    IconButton(onClick = stats, modifier = Modifier.testTag("stats-open")) {
                        Icon(StatsGlyph, contentDescription = "Stats")
                    }
                }
            }
            item(key = "filter") {
                Segmented(listOf(ALL, PENDING), if (pending) 1 else 0, Modifier.fillMaxWidth().padding(bottom = 8.dp)) { pending = it == 1 }
            }
            if (rows.isEmpty() && ui.incoming.isEmpty()) {
                item(key = "none") {
                    Text(
                        if (pending) "Nothing pending" else "Nothing yet",
                        modifier = Modifier.padding(horizontal = 4.dp, vertical = 24.dp),
                        style = MaterialTheme.typography.bodyLarge,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            itemsIndexed(ui.incoming, key = { _, it -> "coming " + it.id }) { i, activity ->
                ActivityRow(activity, said[i], now, coming = true) { open(activity) }
            }
            itemsIndexed(
                rows,
                key = { _, it ->
                    when (it) {
                        is Merged.Plain -> it.activity.key
                        is Merged.Only -> "receipt " + it.line.id
                        is Merged.Invoice -> "invoice " + it.invoice.id
                    }
                },
            ) { _, row ->
                when (row) {
                    is Merged.Only -> ReceiptRow(row.line, expiry) { receipt = row.line }
                    is Merged.Invoice -> InvoiceRow(row.invoice, expiry) { invoice = row.invoice }
                    is Merged.Plain -> {
                        val activity = row.activity
                        ActivityRow(
                            activity,
                            said[ui.incoming.size + lines.indexOf(activity)],
                            now,
                            contact = ui.contacts[activity.key],
                            line = row.line,
                            refund = row.line?.let { expiry.until(it.expiry, it.url) }.orEmpty(),
                        ) {
                            // A bearer note waiting shows its code, to hand over or take back.
                            if (activity.kind == Kind.BEARER && activity.state == State.PENDING) bearer(activity.detail) else open(activity)
                        }
                    }
                }
            }
            item(key = "receipts-failed") { ReceiptsFailed(receipts) }
        }
    }
}

/**
 * The amounts of [rows], listed together, as their lines say them ([msatGroup]);
 * a line that says its cost only has no amount to say, and counts as none.
 */
internal fun amountsSaid(rows: List<Activity>): List<String> =
    msatGroup(rows.map { if (costOnly(it)) 0uL else it.amountMsat })

/** The filters of Activity: everything, or what is still pending. */
internal const val ALL = "All"
internal const val PENDING = "Pending"

/** The lines to list: all of the history, or with `pending` only those still pending, bearer notes waiting among them. */
internal fun lines(ui: Ui, pending: Boolean): List<Activity> =
    shown(ui).filter { !pending || it.state == State.PENDING }

/**
 * The lines of the history to show: those of notes refreshed (a payment to
 * oneself) only in advanced mode.
 */
internal fun shown(ui: Ui): List<Activity> = ui.history.filter { ui.developer || it.kind != Kind.REFRESHED }

/**
 * What a failed line says: Failed, or for a move whose coin the wallet gets back, Coming back
 * and then Came back (the core's `detail` of the move says which, `refund` first).
 */
internal fun failedLineState(activity: Activity): String = when {
    activity.kind != Kind.MOVED -> "Failed"
    activity.detail.startsWith("refunded in ") -> "Came back"
    activity.detail.startsWith("refund ") -> "Coming back"
    else -> "Failed"
}

/**
 * A line of the history: an icon of its kind and direction, what it was,
 * its day, and its amount. One under way or failed says so in place of
 * its day.
 */
@Composable
private fun ActivityRow(
    activity: Activity,
    said: String,
    now: Long,
    coming: Boolean = false,
    contact: String? = null,
    line: ReceiptLine? = null,
    refund: String = "",
    open: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val ended = !coming && activity.state == State.FAILED
    val failedState = failedLineState(activity)
    val lost = failedState == "Failed"
    // A payment with a receipt says where it stands in the receipt's own line, quietly: only one that truly failed is an alarm.
    val quietEnd = ended && line != null && line.state != "failed"
    val failed = ended && lost && !quietEnd
    val under = coming || activity.state == State.PENDING
    val sign = when {
        unsigned(activity) -> ""
        !coming && paid(activity) -> "−"
        else -> "+"
    }
    val tint = when {
        failed -> colors.error
        under -> colors.onSurfaceVariant
        sign == "+" -> colors.primary
        activity.kind == Kind.SWAP -> colors.secondary
        else -> colors.onSurfaceVariant
    }
    Row(
        Modifier.fillMaxWidth().clickable(onClick = open).heightIn(min = 64.dp).padding(horizontal = 4.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Surface(Modifier.size(40.dp), shape = CircleShape, color = tint.copy(alpha = 0.14f)) {
            Box(contentAlignment = Alignment.Center) {
                Icon(glyph(activity, coming, failed), contentDescription = null, Modifier.size(20.dp), tint = tint)
            }
        }
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Text(
                if (activity.kind == Kind.BEARER && !coming) "Bearer note" else title(activity, coming),
                style = MaterialTheme.typography.bodyLarge,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            // Whom it was paid to, or by: a contact.
            (counterpart(activity.kind, contact) ?: donatedTo(activity))?.let {
                Text(
                    it,
                    modifier = Modifier.testTag("row-contact"),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            // What it says it was for, as its payer or payee read it.
            activity.memo?.takeIf { it != line?.description }?.let {
                Text(
                    it,
                    modifier = Modifier.testTag("row-memo"),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            // Its signed receipt, short: what is to be done or where it stands, the same line, not a second one.
            line?.let {
                Text(
                    receiptNote(it, refund),
                    modifier = Modifier.testTag("row-receipt"),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            // The separate code it was paid at.
            activity.code?.let {
                Text(
                    "To $it",
                    modifier = Modifier.testTag("row-code"),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            when {
                ended && !quietEnd -> Text(
                    failedState,
                    style = MaterialTheme.typography.bodySmall,
                    color = if (lost) colors.error else colors.onSurfaceVariant,
                )
                quietEnd -> {}
                // A bearer note says where it stands: Waiting, Taken, Taken back.
                activity.kind == Kind.BEARER && !coming -> Text(
                    bearerLineState(activity.state, activity.detail),
                    modifier = Modifier.testTag(if (under) "pending" else "bearer-state"),
                    style = MaterialTheme.typography.bodySmall,
                    color = if (under) colors.tertiary else colors.onSurfaceVariant,
                )
                under && line != null -> {}
                under -> Text(
                    "Pending",
                    modifier = Modifier.testTag("pending"),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.tertiary,
                )
                else -> activity.at?.let {
                    Text(day(it, now), style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant)
                }
            }
        }
        Spacer(Modifier.width(12.dp))
        Text(
            withFraction(if (costOnly(activity)) refreshCost(activity.feeMsat, activity.state) else "$sign$said"),
            style = Amounts,
            color = when {
                failed -> colors.error
                under -> colors.onSurfaceVariant
                sign == "+" -> colors.primary
                else -> colors.onSurface
            },
        )
    }
}

/** The icon of a line of the history: failed, or its kind and direction. */
private fun glyph(activity: Activity, coming: Boolean, failed: Boolean): ImageVector = when {
    failed -> Icons.Default.Warning
    coming -> Glyphs.down
    else -> when (activity.kind) {
        Kind.LIGHTNING, Kind.INVOICE -> Glyphs.bolt
        Kind.SWAP, Kind.REFRESHED, Kind.HUB_BACKUP, Kind.SENT_TO_SELF -> Glyphs.swap
        Kind.CONTRACT, Kind.CLOSED -> Glyphs.shield
        Kind.SENT, Kind.PAYOUT, Kind.SENT_ONCHAIN, Kind.BEARER, Kind.DUST_DONATION -> Glyphs.up
        Kind.RECEIVED, Kind.MOVED, Kind.FUNDED, Kind.ONCHAIN -> Glyphs.down
    }
}
