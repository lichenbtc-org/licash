package org.licash.wallet.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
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
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import org.licash.core.UpgradeSummary
import org.licash.wallet.Engine
import org.licash.wallet.digits
import org.licash.wallet.explain
import org.licash.wallet.msat
import org.licash.wallet.sat

internal const val UPGRADE_TITLE = "This wallet is from before value notes"
internal const val UPGRADE_INTRO = "Its coins on Bitcoin can be kept. Its notes cannot be read by this build: they would have to be given up."
internal const val UPGRADE_COPY = "A copy of the old wallet is kept beside it, for a build from before value notes to read."
internal const val UPGRADE_NOTHING = "Nothing: it holds no notes, and nothing is under way."
internal const val UPGRADE_KEEP = "Keep the coins, give up the notes"
internal const val UPGRADE_SURE = "Give up what is listed?"
internal const val UPGRADE_SURE_TEXT = "Something worth something or under way is given up with the notes, as listed. This cannot be undone here: " +
    "the copy of the old wallet kept beside it is for a build from before value notes."

/** What stays of the wallet, as label and value rows. */
internal fun upgradeKept(s: UpgradeSummary): List<Pair<String, String>> = buildList {
    add("Coins on Bitcoin (${digits(s.coins.count)})" to sat(s.coins.total))
    s.cold?.let { add("Cold storage coins (${digits(it.count)})" to sat(it.total)) }
    if (s.unconfirmedSpends > 0uL) add("Transactions not yet confirmed, sent again" to digits(s.unconfirmedSpends))
}

/** What is given up, as label and value rows: none when nothing is worth anything or under way. */
internal fun upgradeGivenUp(s: UpgradeSummary): List<Pair<String, String>> = buildList {
    for (n in s.notes) add("Notes at ${name(n.hub)} (${digits(n.count)})" to msat(n.msat))
    if (s.contracts.count > 0uL) add("Contracts not ended (${digits(s.contracts.count)})" to sat(s.contracts.total))
    if (s.payouts > 0uL) add("Payouts under way" to digits(s.payouts))
    if (s.deposits > 0uL) add("Deposits under way" to digits(s.deposits))
    if (s.owedLocks > 0uL) add("Payments owed" to digits(s.owedLocks))
}

/** A fact: its label, which wraps, and its figure, which never does. */
@Composable
private fun Figure(label: String, value: String) {
    Row(Modifier.fillMaxWidth().padding(vertical = 12.dp), horizontalArrangement = Arrangement.spacedBy(16.dp)) {
        Text(label, Modifier.weight(1f).alignByBaseline(), style = MaterialTheme.typography.bodyLarge)
        Text(
            withFraction(value),
            modifier = Modifier.alignByBaseline(),
            style = Amounts,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.End,
            maxLines = 1,
            softWrap = false,
        )
    }
}

/**
 * A wallet from before value notes that could not be opened: what is kept
 * and what is given up, said first, then the owner's choice to keep the
 * coins. What is worth something or under way asks twice.
 */
@Composable
internal fun UpgradeOffer(engine: Engine, summary: UpgradeSummary) {
    val scope = rememberCoroutineScope()
    var asking by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val given = upgradeGivenUp(summary)
    fun give() {
        busy = true
        error = null
        scope.launch {
            engine.keepCoins().onFailure { error = explain(it) }
            busy = false
            asking = false
        }
    }
    Column(
        Modifier.fillMaxSize().padding(horizontal = 24.dp).verticalScroll(rememberScrollState()),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Wordmark(size = 56)
        Spacer(Modifier.height(24.dp))
        Text(UPGRADE_TITLE, style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
        Text(
            UPGRADE_INTRO,
            modifier = Modifier.padding(top = 8.dp).testTag("unopened"),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
        Group("Kept") { for ((label, value) in upgradeKept(summary)) Figure(label, value) }
        Group("Given up") {
            if (given.isEmpty()) {
                Text(UPGRADE_NOTHING, Modifier.padding(vertical = 12.dp), style = MaterialTheme.typography.bodyLarge)
            } else {
                for ((label, value) in given) Figure(label, value)
            }
        }
        Spacer(Modifier.height(12.dp))
        Text(
            UPGRADE_COPY,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
        error?.let { Problem(it) }
        Spacer(Modifier.height(16.dp))
        BigButton(UPGRADE_KEEP, Modifier.fillMaxWidth().testTag("give-up-notes"), enabled = !asking, busy = busy && !asking) {
            if (summary.pending) asking = true else give()
        }
        Spacer(Modifier.height(16.dp))
    }
    if (asking) {
        Sheet(UPGRADE_SURE, dismiss = { asking = false }, dismissable = !busy) {
            Say(UPGRADE_SURE_TEXT)
            for ((label, value) in given) Figure(label, value)
            Spacer(Modifier.height(12.dp))
            BigButton("Give up the notes", Modifier.fillMaxWidth().testTag("confirm-give-up"), danger = true, busy = busy) { give() }
            Spacer(Modifier.height(12.dp))
            BigButton("Cancel", Modifier.fillMaxWidth(), enabled = !busy, quiet = true) { asking = false }
        }
    }
}
