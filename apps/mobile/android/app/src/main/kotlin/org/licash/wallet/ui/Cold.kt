package org.licash.wallet.ui

import android.content.ClipData
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import org.licash.core.ColdStorage
import org.licash.wallet.Engine
import org.licash.wallet.Ui
import org.licash.wallet.explain
import org.licash.wallet.sat

/** The kinds of address an xpub's wallet may use: native segwit or taproot. */
internal val COLD_SCRIPTS = listOf("wpkh" to "Native segwit (bc1q)", "tr" to "Taproot (bc1p)")

/**
 * Whether `key` needs the kind of its addresses chosen: an xpub or tpub
 * names either; a zpub or vpub native segwit alone.
 */
internal fun needsScript(key: String): Boolean = key.trim().let { it.startsWith("xpub") || it.startsWith("tpub") }

/** Rules typed in, if each is: a threshold, an amount kept below it, a fee limit above 0% and at most 100%. */
internal data class ColdForm(val threshold: ULong, val keep: ULong, val maxFeePercent: Double)

internal fun coldForm(threshold: String, keep: String, percent: String): ColdForm? {
    val t = threshold.trim().replace(",", "").toULongOrNull() ?: return null
    val k = keep.trim().replace(",", "").ifEmpty { "0" }.toULongOrNull() ?: return null
    val p = percent.trim().toDoubleOrNull() ?: return null
    if (k > t || !(p > 0.0 && p <= 100.0)) return null
    return ColdForm(t, k, p)
}

/** The form's rules until changed: withdrawals of at least 800,000 sat, 1% in fees at most. */
private const val COLD_THRESHOLD = 1_000_000uL
private const val COLD_KEEP = 200_000uL
private const val COLD_FEE_PERCENT = "1"

private const val COLD_MEANS =
    "Automatically send extra bitcoin to a fresh cold storage address. Licash can see that account's balance but can't spend it. Never enter private keys."

private const val BRING_BACK =
    "To bring funds back, send them from your cold storage to an onchain address shown in Receive. " +
        "Licash finds the coin and offers to protect it or move it into notes."

private const val VERIFY_MEANS =
    "Open your cold storage and compare its public key and address type with the ones below. " +
        "Funds withdrawn to a key you do not control cannot be recovered."

private const val ADDRESS_LATER =
    "Licash shows the first address only once this is saved, and a withdrawal can follow at once if your notes " +
        "already exceed the threshold. This review checks the public key and address type, not an address."

private val KEY_IN_TEXT = Regex("[xztv]pub[1-9A-HJ-NP-Za-km-z]{100,115}")

internal fun coldKeyIn(text: String): String? = text.trim().takeIf { KEY_IN_TEXT.matches(it) }

/** The kind of address `key` names, given the `chosen` one: a zpub or vpub's is native segwit alone. */
internal fun coldScriptFor(key: String, chosen: String): String = if (needsScript(key)) chosen else "wpkh"

/** The name of the kind of address `script`, as the setup shows it. */
internal fun coldScriptName(script: String): String = COLD_SCRIPTS.firstOrNull { it.first == script }?.second ?: script

/** Whether saving sends withdrawals somewhere other than before: no cold storage yet, or another key or kind. */
internal fun destinationChanged(beforeKey: String?, beforeScript: String?, key: String, script: String): Boolean =
    beforeKey == null || beforeKey != key.trim() || beforeScript != script

internal fun coldRulePreview(f: ColdForm): String {
    val least = f.threshold - f.keep
    val minimum = if (least > 0uL) " Minimum withdrawal: ${sat(least)}." else ""
    return "Above ${sat(f.threshold)} in Licash, send the excess over ${sat(f.keep)} to cold storage, before fees.$minimum " +
        "Wait if fees exceed ${f.maxFeePercent}% or no single hub can cover the withdrawal and fees."
}

/**
 * Cold storage: what the external wallet holds and where the next
 * withdrawal goes, with its rules; or a form to set it up.
 */
@Composable
internal fun ColdPage(engine: Engine, ui: Ui) {
    val cold = ui.cold
    var editing by remember { mutableStateOf(false) }
    if (cold == null || editing) {
        ColdSetup(engine, cold) { editing = false }
        return
    }
    Group("") {
        Line("Balance", sat(cold.balance), tag = "cold-balance")
        Divider()
        Line("Coins", "${cold.coins}", tag = "cold-coins")
        Divider()
        Line("Checked", cold.scanned?.let { "from block ${cold.birthday} to $it" } ?: "Not yet, on the next sync")
        cold.pending?.let {
            Divider()
            Line("Withdrawal", "Under way", tag = "cold-pending")
        }
    }
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    val copy: (String, String) -> Unit = { label, text ->
        scope.launch { clipboard.setClipEntry(ClipEntry(ClipData.newPlainText(label, text))) }
    }
    Group("Rules") {
        Line("Withdraw past", sat(cold.threshold))
        Divider()
        Line("Keep", sat(cold.keep))
        Divider()
        Line("Most in fees", "${cold.maxFeePercent}%")
        Divider()
        // Too long for a line's end: whole, under their names.
        Fact("Next address", cold.next, copy, tag = "cold-next")
        Divider()
        Fact("Key", cold.key, copy)
    }
    Group("Bringing funds back") { Say(BRING_BACK) }
    var error by remember { mutableStateOf<String?>(null) }
    BigButton("Change rules", Modifier.fillMaxWidth().testTag("cold-edit"), quiet = true) { editing = true }
    Spacer(Modifier.height(12.dp))
    BigButton("Stop withdrawing", Modifier.fillMaxWidth().testTag("cold-clear"), danger = true) {
        scope.launch { engine.clearCold().onFailure { error = explain(it) } }
    }
    error?.let { Problem(it) }
}

@Composable
private fun ColdSetup(engine: Engine, before: ColdStorage?, done: () -> Unit) {
    val scope = rememberCoroutineScope()
    var key by remember { mutableStateOf(before?.key ?: "") }
    var script by remember { mutableStateOf(before?.script ?: "wpkh") }
    var threshold by remember { mutableStateOf((before?.threshold ?: COLD_THRESHOLD).toString()) }
    var keep by remember { mutableStateOf((before?.keep ?: COLD_KEEP).toString()) }
    var percent by remember { mutableStateOf(before?.maxFeePercent?.toString() ?: COLD_FEE_PERCENT) }
    var birthday by remember { mutableStateOf(before?.birthday?.toString() ?: "") }
    var error by remember { mutableStateOf<String?>(null) }
    val birthdaySet = remember { birthday.isNotBlank() }
    var scanning by remember { mutableStateOf(false) }
    var reviewing by remember { mutableStateOf(false) }
    val form = coldForm(threshold, keep, percent)
    val born = birthday.trim().ifEmpty { null }?.let { it.toUIntOrNull() ?: return@let null }
    val bornOk = birthday.isBlank() || born != null
    if (reviewing && form != null) {
        val kind = coldScriptFor(key, script)
        ColdReview(
            key.trim(),
            kind,
            form,
            changed = destinationChanged(before?.key, before?.script, key, kind),
            error = error,
            back = { reviewing = false; error = null },
        ) {
            scope.launch {
                engine.setCold(key.trim(), if (needsScript(key)) script else null, form.threshold, form.keep, form.maxFeePercent, born)
                    .onSuccess { done() }
                    .onFailure { error = explain(it) }
            }
        }
        return
    }
    Say(COLD_MEANS)
    Column(Modifier.padding(vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        if (scanning) {
            Scanner(Modifier.fillMaxWidth().aspectRatio(1f).clip(RoundedCornerShape(24.dp))) { text ->
                scanning = false
                val found = coldKeyIn(text)
                if (found != null) {
                    key = found
                    error = null
                } else {
                    key = ""
                    error = "Scan just the account public key (xpub, zpub, tpub or vpub)."
                }
            }
        }
        ColdField(key, { key = it; error = null }, "Extended public key", "zpub, or xpub with its kind of address", "cold-key")
        TextButton(onClick = { scanning = !scanning }, modifier = Modifier.testTag("cold-scan")) {
            Text(if (scanning) "Stop scanning" else "Scan its QR code")
        }
        if (needsScript(key)) {
            Segmented(COLD_SCRIPTS.map { it.second }, COLD_SCRIPTS.indexOfFirst { it.first == script }.coerceAtLeast(0)) {
                script = COLD_SCRIPTS[it].first
            }
            Spacer(Modifier.height(8.dp))
        }
        ColdField(threshold, { threshold = it }, "Withdraw above (sat)", "Based on your available Licash balance", "cold-threshold", number = true)
        ColdField(keep, { keep = it }, "Keep for spending (sat)", "Before fees, no more than the threshold", "cold-keep", number = true)
        ColdField(percent, { percent = it }, "Maximum fee (%)", "Between 0 and 100%, excluding zero", "cold-fee", number = true)
        val birthdayField: @Composable () -> Unit = {
            ColdField(
                birthday,
                { birthday = it },
                "Wallet birthday (block)",
                "Where to start counting its coins; empty for now",
                "cold-birthday",
                number = true,
                failed = !bornOk,
            )
        }
        if (!birthdaySet) {
            More("Wallet birthday (optional)", Modifier.testTag("cold-more")) { birthdayField() }
        } else {
            birthdayField()
        }
    }
    form?.let { Say(coldRulePreview(it)) }
    error?.let { Problem(it) }
    BigButton(
        "Review",
        Modifier.fillMaxWidth().testTag("cold-review"),
        enabled = !scanning && key.isNotBlank() && form != null && bornOk,
    ) {
        error = null
        reviewing = true
    }
    if (before != null) {
        Spacer(Modifier.height(12.dp))
        BigButton("Cancel", Modifier.fillMaxWidth(), quiet = true) { done() }
    }
}

/**
 * What saving would do, before it does: the public key and kind of address
 * to compare with the cold storage itself (confirmed by the switch when
 * the destination is new or changed), and the rules. Nothing is saved
 * until `save`.
 */
@Composable
private fun ColdReview(
    key: String,
    script: String,
    form: ColdForm,
    changed: Boolean,
    error: String?,
    back: () -> Unit,
    save: () -> Unit,
) {
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    val copy: (String, String) -> Unit = { label, text ->
        scope.launch { clipboard.setClipEntry(ClipEntry(ClipData.newPlainText(label, text))) }
    }
    var matches by remember { mutableStateOf(false) }
    Say(if (changed) VERIFY_MEANS else "Withdrawals keep going to the same cold storage; only the rules change.")
    Group("Check against your cold storage") {
        Fact("Public key", key, copy, tag = "cold-review-key")
        Divider()
        Line("Address type", coldScriptName(script), tag = "cold-review-script")
    }
    Say(coldRulePreview(form))
    if (changed) {
        Say(ADDRESS_LATER)
        Toggle("Matches my cold storage", matches, sub = "The public key and address type are the same there") { matches = it }
    }
    error?.let { Problem(it) }
    Spacer(Modifier.height(12.dp))
    BigButton(
        "Save and start withdrawing",
        Modifier.fillMaxWidth().testTag("cold-save"),
        enabled = matches || !changed,
        onClick = save,
    )
    Spacer(Modifier.height(12.dp))
    BigButton("Back", Modifier.fillMaxWidth().testTag("cold-review-back"), quiet = true, onClick = back)
}

@Composable
private fun ColdField(
    value: String,
    change: (String) -> Unit,
    label: String,
    hint: String,
    tag: String,
    number: Boolean = false,
    failed: Boolean = false,
) {
    OutlinedTextField(
        value = value,
        onValueChange = change,
        modifier = Modifier.fillMaxWidth().testTag(tag),
        singleLine = true,
        label = { Text(label) },
        supportingText = { Text(hint) },
        isError = failed,
        keyboardOptions = KeyboardOptions(
            keyboardType = if (number) KeyboardType.Decimal else KeyboardType.Ascii,
            imeAction = ImeAction.Done,
        ),
        shape = RoundedCornerShape(14.dp),
        textStyle = MaterialTheme.typography.bodyMedium,
    )
}
