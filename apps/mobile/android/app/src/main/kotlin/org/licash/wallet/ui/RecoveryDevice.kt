package org.licash.wallet.ui

import android.content.Intent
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
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.licash.core.FrozenHub
import org.licash.core.HubExport
import org.licash.wallet.AppLog
import org.licash.wallet.Engine
import org.licash.wallet.Ui
import org.licash.wallet.explain
import org.licash.wallet.host
import org.licash.wallet.msat
import org.licash.wallet.shareExport

private const val RECOVERY_DEVICE_MEANS =
    "A second wallet of yours, on a computer or server, can claim this phone's money onchain if a hub stops working. " +
        "Scan its pairing code, then export a hub to it."

private const val RECOVERY_DEVICE_COMMAND = "On the other wallet: licash-wallet device pair"

private const val FROZEN_MEANS =
    "Exported, the hub is frozen here: the phone pays nothing there, and still receives. " +
        "Export again to hand over what arrived since. A backup made before the export does not know of it."

private const val UNFREEZE_MEANS =
    "Only once the other wallet gave this money up: if both claim it, neither gets it, and what you spend here is lost to its claim."

private const val UNFREEZE_COMMAND = "On the other wallet: licash-wallet device discard"

/**
 * The phone's notes at a hub handed to a recovery device, a wallet with contracts:
 * the hubs frozen, each exported again or unfrozen, and a new export.
 */
@Composable
fun RecoveryDevicePage(engine: Engine, ui: Ui) {
    val scope = rememberCoroutineScope()
    var frozen by remember { mutableStateOf<List<FrozenHub>>(emptyList()) }
    var exporting by remember { mutableStateOf<Pair<String, String>?>(null) }
    var unfreezing by remember { mutableStateOf<FrozenHub?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    fun load() {
        scope.launch { engine.exportedHubs().onSuccess { frozen = it }.onFailure { error = explain(it) } }
    }
    LaunchedEffect(Unit) { load() }
    Say(RECOVERY_DEVICE_MEANS)
    if (ui.developer) Say(RECOVERY_DEVICE_COMMAND)
    if (frozen.isNotEmpty()) {
        Group("Frozen") {
            frozen.forEachIndexed { i, f ->
                if (i > 0) Divider()
                Entry(host(f.hub), Modifier.testTag("frozen-hub"), sub = "Exported to ${f.pairing.takeLast(8)}")
                TextButton(onClick = { exporting = f.hub to f.pairing }, modifier = Modifier.testTag("export-again")) {
                    Text("Export again")
                }
                TextButton(onClick = { unfreezing = f }, modifier = Modifier.testTag("unfreeze")) { Text("Unfreeze") }
            }
        }
        Say(FROZEN_MEANS)
    }
    val open = ui.hubs.filter { h -> frozen.none { it.hub.trimEnd('/') == h.url.trimEnd('/') } }
    if (open.isNotEmpty()) {
        Group("Export to a recovery device") { NewExport(open.map { it.url }) { hub, code -> exporting = hub to code } }
    }
    error?.let { Problem(it) }
    exporting?.let { (hub, code) ->
        ExportSheet(engine, hub, code) { exporting = null; load() }
    }
    unfreezing?.let { f ->
        UnfreezeSheet(engine, f, ui.developer) { unfreezing = null; load() }
    }
}

/** A hub of `hubs` chosen, and the recovery device's pairing code scanned or pasted. */
@Composable
private fun NewExport(hubs: List<String>, chosen: (String, String) -> Unit) {
    val scope = rememberCoroutineScope()
    val clipboard = LocalClipboard.current
    var hub by remember { mutableStateOf(hubs.first()) }
    var code by remember { mutableStateOf("") }
    var scanning by remember { mutableStateOf(false) }
    hubs.forEachIndexed { i, h ->
        if (i > 0) Divider()
        Entry(host(h), Modifier.testTag("export-hub"), value = if (h == hub) "Chosen" else null, onClick = { hub = h })
    }
    if (scanning) {
        Scanner(Modifier.fillMaxWidth().aspectRatio(1f).clip(RoundedCornerShape(24.dp))) {
            code = it.trim()
            scanning = false
        }
    }
    OutlinedTextField(
        value = code,
        onValueChange = { code = it },
        modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp).testTag("pairing-code"),
        singleLine = true,
        label = { Text("The recovery device's pairing code") },
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
        shape = RoundedCornerShape(14.dp),
    )
    TextButton(onClick = { scanning = !scanning }, modifier = Modifier.testTag("scan-pairing")) {
        Text(if (scanning) "Stop scanning" else "Scan")
    }
    TextButton(
        onClick = {
            scope.launch {
                val clip = clipboard.getClipEntry()?.clipData
                clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString()?.trim()?.let { code = it }
            }
        },
        modifier = Modifier.testTag("paste-pairing"),
    ) { Text("Paste") }
    BigButton(
        "Export",
        Modifier.fillMaxWidth().padding(vertical = 8.dp).testTag("export-to-device"),
        enabled = code.isNotBlank(),
    ) { chosen(hub, code.trim()) }
}

/**
 * The hub `hub` frozen and its notes exported to the pairing `code`, once
 * confirmed: written to a file, then shared. Never as text: an export of
 * many notes runs to megabytes, more than Android hands between apps.
 */
@Composable
private fun ExportSheet(engine: Engine, hub: String, code: String, dismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    var busy by remember { mutableStateOf(false) }
    var made by remember { mutableStateOf<HubExport?>(null) }
    var share by remember { mutableStateOf<Intent?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    Sheet("Export to your recovery device", dismiss = dismiss, dismissable = !busy) {
        when (val done = made) {
            null -> {
                Say("Freezes ${host(hub)} here until unfrozen: the phone pays nothing there meanwhile.")
                BigButton(
                    "Freeze and export",
                    Modifier.fillMaxWidth().testTag("confirm-export"),
                    danger = true,
                    enabled = !busy,
                    busy = busy,
                ) {
                    busy = true
                    scope.launch {
                        engine.exportHub(hub, code).onSuccess { made = it; error = null }.onFailure { error = explain(it) }
                        made?.let { done ->
                            runCatching { withContext(Dispatchers.IO) { shareExport(context, done.export, hub) } }
                                .onSuccess { share = it }
                                .onFailure {
                                    AppLog.warn("writing the export", it)
                                    error = "Could not write the export: ${it.message}"
                                }
                        }
                        busy = false
                    }
                }
            }
            else -> {
                val stuck = if (done.locks > 0u) ", and ${done.locks} stuck payments worth ${msat(done.lockedMsat)}" else ""
                Text(
                    "${done.notes} notes worth ${msat(done.amountMsat)}$stuck. " +
                        "Send this file to the recovery device and import it there (licash-wallet device import FILE).",
                    Modifier.testTag("exported"),
                    style = MaterialTheme.typography.bodyLarge,
                )
                Spacer(Modifier.height(12.dp))
                BigButton("Share file", Modifier.fillMaxWidth().testTag("share-export"), enabled = share != null) {
                    share?.let { intent ->
                        runCatching { context.startActivity(intent) }.onFailure { error = "Could not share it: ${it.message}" }
                    }
                }
                TextButton(onClick = dismiss, modifier = Modifier.testTag("export-done")) { Text("Done") }
            }
        }
        error?.let { Problem(it) }
    }
}

/** The hub of `frozen` unfrozen, once confirmed the other wallet gave its money up. */
@Composable
private fun UnfreezeSheet(engine: Engine, frozen: FrozenHub, developer: Boolean, dismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    Sheet("Unfreeze ${host(frozen.hub)}", dismiss = dismiss, dismissable = !busy) {
        Say(UNFREEZE_MEANS)
        if (developer) Say(UNFREEZE_COMMAND)
        BigButton(
            "The other wallet gave it up",
            Modifier.fillMaxWidth().testTag("confirm-unfreeze"),
            danger = true,
            enabled = !busy,
            busy = busy,
        ) {
            busy = true
            scope.launch {
                engine.unfreezeHub(frozen.hub).onSuccess { dismiss() }.onFailure { error = explain(it) }
                busy = false
            }
        }
        error?.let { Problem(it) }
    }
}
