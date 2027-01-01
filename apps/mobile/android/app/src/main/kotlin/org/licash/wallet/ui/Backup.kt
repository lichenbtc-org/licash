package org.licash.wallet.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PersistableBundle
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import java.time.LocalDate
import kotlinx.coroutines.launch
import org.licash.core.BackupFound
import org.licash.core.HubBackupStatus
import org.licash.core.HubRestore
import org.licash.wallet.AppLog
import org.licash.wallet.AutoBackup
import org.licash.wallet.Engine
import org.licash.wallet.PHRASE_WORDS
import org.licash.wallet.Ui
import org.licash.wallet.at
import org.licash.wallet.backupName
import org.licash.wallet.digits
import org.licash.wallet.explain
import org.licash.wallet.msat
import org.licash.wallet.parsePhrase
import org.licash.wallet.phraseCopy
import org.licash.wallet.rememberOwner

private const val ONE_COPY = "Use it on one device only: a wallet live on two devices can lose money."

/** Settings' backup page: the recovery words, automatic backups, and a file of everything. */
@Composable
internal fun BackupPage(engine: Engine, ui: Ui) {
    var words by remember { mutableStateOf(false) }
    var auto by remember { mutableStateOf(false) }
    var file by remember { mutableStateOf(false) }
    Group("") {
        Entry("Recovery words", sub = "Your keys, on paper", tag = "backup-words") { words = true }
        Divider()
        Entry("Automatic backup", sub = autoBackupSummary(ui), tag = "backup-auto") { auto = true }
        Divider()
        Entry("Backup file", sub = "Everything, as of now", tag = "backup-file") { file = true }
    }
    if (words) Phrase(engine) { words = false }
    if (auto) AutoBackupSheet(engine, ui) { auto = false }
    if (file) BackupFile(engine, ui) { file = false }
}

/** How automatic backups stand, in a line: the folder's, or the system's if that alone is on. */
internal fun autoBackupSummary(ui: Ui): String =
    if (ui.backup == null && ui.systemBackup) {
        ui.systemBackupProblem?.let { "Failing: $it" } ?: "On, in the phone's own backup"
    } else {
        autoBackupState(ui.backup)
    }

/** How automatic backups stand, in a line. */
internal fun autoBackupState(backup: AutoBackup?): String = when {
    backup == null -> "Off: everything, to a folder you sync"
    backup.problem != null -> "Failing: ${backup.problem}"
    backup.at == null -> "On, none written yet"
    else -> "On, last ${at(backup.at / 1000)}"
}

/** What the phone's own backup switch says it does, and when. */
internal const val SYSTEM_BACKUP_SAYS = "Keeps a sealed copy in your phone's system backup (Google's or your phone " +
    "maker's), about once a day. It can be read only with your recovery words."

/** What the hub backups switch says it does. */
internal const val HUB_BACKUPS_SAYS = "Keeps a sealed copy of your notes at your hubs, for about 2 sats a day for each. " +
    "It can be read only with your recovery words."

/** Where the backups at one hub stand, in a line: when last saved, how the last check went, why a later write was not saved and why a contract's record was not. */
internal fun hubBackupLine(status: HubBackupStatus): String {
    val saved = status.lastWrittenAt?.let { "Saved ${at(it)}" } ?: status.lastReason?.let { "Not saved: $it" } ?: "Not saved yet"
    val check = when {
        status.auditOk == true -> ", last check ok"
        status.auditOk == false -> ", last check failed${status.auditReason?.let { ": $it" } ?: ""}"
        else -> ""
    }
    val since = if (status.lastWrittenAt != null) status.lastReason?.let { ". Not saved since: $it" } ?: "" else ""
    val record = status.recordReason?.let { ". Contract record not saved: $it" } ?: ""
    return saved + check + since + record
}

/** What a look for backups at hubs found, in a line. */
internal fun hubRestoreSummary(found: HubRestore): String {
    val made = found.madeAt ?: return "No backup of this wallet found at your hubs."
    return "Found at ${name(found.from.orEmpty())}, made ${at(made.toLong())}: " +
        "${found.notes} notes taken, ${msat(found.balanceMsat)} in all."
}

/** Said of contracts a look brought back that are held: closing one asks her first, as for any restored copy. */
internal const val RESTORED_HELD_SAYS = "Held until you confirm this is the only copy in use: closing one asks first."

/** The contracts a look brought back, in a line: none if none came. */
internal fun hubRestoreContracts(found: HubRestore): String? = when (found.contracts) {
    0u -> null
    1u -> "1 contract brought back."
    else -> "${found.contracts} contracts brought back."
}

/** Whether any contract a look brought back is held: those whose recovery did not come with them. */
internal fun hubRestoreHolds(found: HubRestore): Boolean = found.contracts > found.recoveries

/** The look for backups at hubs ([Engine.lookForHubBackups]): its progress, then what it found, and the hubs it did not reach. */
@Composable
internal fun HubRestoreSheet(engine: Engine, ui: Ui) {
    val shown = ui.hubRestore ?: return
    val scope = rememberCoroutineScope()
    val found = shown.found
    Sheet("Hub backups", engine::hubRestoreSeen) {
        if (shown.looking) {
            Say("Looking for a backup at your hubs")
            Say("You can carry on meanwhile: what is found is added when it is.")
            BigButton("Skip", Modifier.fillMaxWidth().testTag("hub-restore-skip"), quiet = true) { engine.hubRestoreSeen() }
            return@Sheet
        }
        if (found != null) {
            Say(hubRestoreSummary(found))
            hubRestoreContracts(found)?.let { Say(it) }
            if (hubRestoreHolds(found)) Say(RESTORED_HELD_SAYS)
            if (found.unreachable.isNotEmpty()) {
                Problem("Not reached: ${found.unreachable.joinToString { name(it) }}. Look again once they answer.")
            }
            found.problems.forEach { Problem(it) }
            found.contractProblems.forEach { Problem(it) }
        }
        shown.problem?.let { Problem(it) }
        Spacer(Modifier.height(8.dp))
        BigButton("Look again", Modifier.fillMaxWidth().testTag("hub-restore-again"), quiet = true) {
            scope.launch { engine.lookForHubBackups() }
        }
        Spacer(Modifier.height(8.dp))
        BigButton("Done", Modifier.fillMaxWidth().testTag("hub-restore-done"), onClick = engine::hubRestoreSeen)
    }
}

/**
 * The sealed backups that need nothing set up, each with its switch, what it
 * costs and where it goes. `run` does what turning one takes; not turned
 * while `busy`.
 */
@Composable
internal fun SealedBackups(engine: Engine, ui: Ui, busy: Boolean, run: (suspend () -> Result<Unit>) -> Unit) {
    Toggle("Hub backups", ui.hubBackups, sub = HUB_BACKUPS_SAYS, enabled = !busy) { run { engine.setHubBackups(it) } }
    Divider()
    Toggle("Phone's own backup", ui.systemBackup, sub = SYSTEM_BACKUP_SAYS, enabled = !busy) { run { engine.setSystemBackup(it) } }
    if (ui.systemBackup) ui.systemBackupProblem?.let { Problem(it) }
}

/**
 * Automatic backups: a folder chosen, written to whenever the wallet changes,
 * and the [SealedBackups]. `first`, from the page a new wallet is backed up
 * on, which has those: the folder alone, and no Back up now.
 */
@Composable
internal fun AutoBackupSheet(engine: Engine, ui: Ui, first: Boolean = false, dismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    fun run(step: suspend () -> Result<Unit>) {
        busy = true
        error = null
        scope.launch {
            step().onFailure { error = explain(it) }
            busy = false
        }
    }
    val choosing = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri != null) run { engine.startBackups(uri) }
    }
    val backup = ui.backup
    Sheet(if (first) "Backup folder" else "Automatic backup", dismiss, dismissable = !busy) {
        Say(BACKUP_SAVES)
        Say(BACKUP_SYNC)
        if (!first) {
            SealedBackups(engine, ui, busy, ::run)
            if (ui.hubBackups) {
                ui.hubBackupStatus.forEach { Line(it.hub.substringAfter("://"), hubBackupLine(it), tag = "hub-backup") }
            }
            BigButton("Look for hub backups again", Modifier.fillMaxWidth().testTag("hub-restore"), quiet = true, enabled = !busy) {
                dismiss()
                scope.launch { engine.lookForHubBackups() }
            }
        }
        if (backup != null) {
            Line("Last backup", backup.at?.let { at(it / 1000) } ?: "None yet", tag = "backup-at")
            backup.problem?.let { Problem(it) }
        }
        error?.let { Problem(it) }
        Spacer(Modifier.height(8.dp))
        if (backup == null) {
            BigButton(if (busy) "Saving…" else "Choose folder", Modifier.fillMaxWidth().testTag("backup-choose"), enabled = !busy) {
                choosing.launch(null)
            }
            return@Sheet
        }
        // A wallet just made has written its first backup at once: nothing to back up again.
        if (!first) {
            BigButton(if (busy) "Saving…" else "Back up now", Modifier.fillMaxWidth().testTag("backup-now"), enabled = !busy) {
                run { engine.backupAgain() }
            }
            Spacer(Modifier.height(8.dp))
        }
        BigButton("Another folder", Modifier.fillMaxWidth(), quiet = true, enabled = !busy) { choosing.launch(null) }
        Spacer(Modifier.height(8.dp))
        BigButton("Turn off", Modifier.fillMaxWidth().testTag("backup-off"), quiet = true, enabled = !busy) {
            engine.stopBackups()
        }
    }
}

/**
 * The recovery words, behind a warning, a tap and the phone's screen lock if it
 * has one; out of screenshots while shown.
 * Copied only past a second warning, recommending paper or a copy kept
 * offline.
 */
@Composable
internal fun Phrase(engine: Engine, dismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    var words by remember { mutableStateOf<List<String>?>(null) }
    var birthday by remember { mutableStateOf<UInt?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var copying by remember { mutableStateOf(false) }
    var copied by remember { mutableStateOf(false) }
    val clipboard = LocalClipboard.current
    val context = LocalContext.current
    val owner = rememberOwner()
    val wordless by produceState(false) { value = engine.wordless() }
    Sheet(if (copying) "Copy the words?" else "Recovery words", dismiss, secure = true) {
        val shown = words
        if (wordless) {
            Say(NO_WORDS)
            BigButton("Done", Modifier.fillMaxWidth().testTag("no-words-done"), onClick = dismiss)
            return@Sheet
        }
        if (shown == null) {
            Say("Anyone with these words can take your money. Write them on paper and never share them.")
            Say(BACKUP_BOTH)
            error?.let { Problem(it) }
            BigButton("Show words", Modifier.fillMaxWidth().testTag("show-words")) {
                error = null
                owner("Unlock to show your recovery words") {
                    scope.launch {
                        engine.backupPhrase().onSuccess {
                            words = it
                        }.onFailure { error = explain(it) }
                        birthday = engine.birthday().getOrNull()
                    }
                }
            }
        } else if (copying) {
            Problem(COPY_WARNING)
            Say(COPY_ADVICE)
            Spacer(Modifier.height(8.dp))
            BigButton("Copy anyway", Modifier.fillMaxWidth().testTag("copy-words-confirm")) {
                // The words and, on a line after them, the birthday: what the restore reads back.
                val text = phraseCopy(shown, birthday)
                scope.launch { clipboard.setClipEntry(ClipEntry(secret("Recovery words", text))) }
                clearLater(context, text)
                copying = false
                copied = true
            }
            Spacer(Modifier.height(8.dp))
            BigButton("Back", Modifier.fillMaxWidth().testTag("copy-words-back"), quiet = true) { copying = false }
        } else {
            WordList(shown)
            // The birthday is part of what is written down, so it sits right under the words.
            birthday?.let {
                Spacer(Modifier.height(4.dp))
                Line("Wallet birthday", "Block ${digits(it.toULong())}", tag = "birthday")
                Say(WRITE_DOWN)
            }
            Spacer(Modifier.height(4.dp))
            if (copied) Say(WORDS_COPIED)
            val due = engine.prefs.wordsDue
            if (due) {
                BigButton("I wrote them down", Modifier.fillMaxWidth().testTag("words-recorded")) {
                    engine.prefs.wordsDue = false
                    dismiss()
                }
            }
            BigButton("Done", Modifier.fillMaxWidth().testTag("words-done"), quiet = due, onClick = dismiss)
            Spacer(Modifier.height(8.dp))
            // Once copied, the button says so and rests: tapped again it would ask the same warning again.
            BigButton(
                if (copied) "Copied" else "Copy words",
                Modifier.fillMaxWidth().testTag("copy-words"),
                quiet = true,
                enabled = !copied,
            ) { copying = true }
        }
    }
}

/** Said in place of the words of a wallet with none, made before they were 12. */
internal const val NO_WORDS = "This wallet is from an older version, and its 24 words no longer restore it. Send what it holds to a new wallet. Until then, only a backup file restores it."

/** Said under the words and the birthday shown: both are written down. */
internal const val WRITE_DOWN = "Write down the words and the birthday."

/** Said before the words are copied: why a copy is worse than paper. */
internal const val COPY_WARNING =
    "Copied words can be read by other apps, keyboards and clipboard sync, and anyone who gets them can take your money."

/** What to do with a copy, if made at all. */
internal const val COPY_ADVICE =
    "Paper, or another copy kept offline, is safest. If you copy them, paste them only into a place kept " +
        "offline, like a password manager that never syncs. Still better than no backup."

/**
 * Said once the words are copied: why they should not stay on the
 * clipboard, and how to clear it, said so that it cannot be read as
 * overwriting where they were pasted.
 */
internal const val WORDS_COPIED = "The words are now on your clipboard, where other apps can read them. " +
    "Paste them somewhere safe, then clear the clipboard by copying any other text."

/** `text` to copy, marked sensitive: Android shows no preview of it. */
internal fun secret(label: String, text: String): ClipData = ClipData.newPlainText(label, text).apply {
    description.extras = PersistableBundle().apply { putBoolean("android.content.extra.IS_SENSITIVE", true) }
}

/**
 * Clears the clipboard `after` ms from now if it still holds `text`, as
 * copied: left there, any app able to read it later could. Whatever was
 * copied since is left alone, and so is all of it if the app can't read
 * the clipboard then (in the background, Android shows it none).
 */
internal fun clearLater(context: Context, text: String, after: Long = SECRET_KEPT_MS) {
    val clipboard = context.applicationContext.getSystemService(ClipboardManager::class.java) ?: return
    Handler(Looper.getMainLooper()).postDelayed({
        runCatching {
            if (clipboard.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString() != text) return@runCatching
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) clipboard.clearPrimaryClip()
            else clipboard.setPrimaryClip(ClipData.newPlainText("", ""))
        }.onFailure { AppLog.warn("clearing a secret copied", it) }
    }, after)
}

/** How long a secret copied stays on the clipboard ([clearLater]). */
internal const val SECRET_KEPT_MS = 60_000L

/** The words numbered, in two columns read down the first then the second. */
@Composable
private fun WordList(words: List<String>) {
    val half = (words.size + 1) / 2
    Row(Modifier.fillMaxWidth().testTag("words"), horizontalArrangement = Arrangement.spacedBy(24.dp)) {
        for (column in listOf(0 until half, half until words.size)) {
            Column(Modifier.weight(1f)) {
                for (i in column) {
                    Row(Modifier.padding(vertical = 4.dp)) {
                        Text(
                            "${i + 1}",
                            Modifier.width(28.dp),
                            style = MaterialTheme.typography.bodyLarge,
                            color = MaterialTheme.colorScheme.outline,
                        )
                        Text(words[i], Modifier.testTag("word ${i + 1}"), style = MaterialTheme.typography.bodyLarge)
                    }
                }
            }
        }
    }
}

/** A file of everything the wallet holds, saved where the user picks, past the phone's screen lock if it has one: it is not encrypted. */
@Composable
private fun BackupFile(engine: Engine, ui: Ui, dismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var saved by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val owner = rememberOwner()
    val saving = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/octet-stream")) {
        uri ->
        if (uri != null) {
            busy = true
            error = null
            scope.launch {
                engine.exportBackup(uri).onSuccess { saved = true }.onFailure { error = explain(it) }
                busy = false
            }
        }
    }
    Sheet("Backup file", dismiss, dismissable = !busy) {
        if (saved) {
            Say("Saved. Save a new one after new payments.")
            BigButton("Done", Modifier.fillMaxWidth().testTag("backup-done"), onClick = dismiss)
            return@Sheet
        }
        Say("Everything this wallet holds, as of now. It is not encrypted: keep it private.")
        Say(ONE_COPY)
        error?.let { Problem(it) }
        BigButton(
            if (busy) "Saving…" else "Save file",
            Modifier.fillMaxWidth().testTag("save-backup"),
            enabled = !busy,
        ) { owner("Unlock to save a backup file") { saving.launch(backupName(ui.network, LocalDate.now())) } }
    }
}

/** What restoring from the words alone brings back: the backups are looked for, none promised. */
internal const val RESTORE_WORDS = "Your keys, and any sealed backup found"

/** No wallet yet: one brought back from a backup file, or from its recovery words. */
@Composable
internal fun Restore(engine: Engine, dismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    var typing by remember { mutableStateOf(false) }
    var text by remember { mutableStateOf("") }
    var born by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    // From a backup folder: the folder, then the words, then the backup found.
    var folder by remember { mutableStateOf<Uri?>(null) }
    var found by remember { mutableStateOf<BackupFound?>(null) }
    // Found in the phone's own backup, which the system restored with the app: no folder.
    var fromSystem by remember { mutableStateOf(false) }
    fun run(restore: suspend () -> Result<Unit>) {
        busy = true
        error = null
        scope.launch {
            restore().onFailure { error = explain(it) }
            busy = false
        }
    }
    val opening = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) run { engine.restoreBackup(uri) }
    }
    val choosing = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri != null) {
            folder = uri
            typing = true
        }
    }
    Sheet("Restore a wallet", dismiss, dismissable = !busy, secure = typing) {
        if (!typing) {
            Say(ONE_COPY)
            error?.let { Problem(it) }
            Entry("Backup folder", sub = "Everything, as last backed up", tag = "restore-folder") {
                if (!busy) choosing.launch(null)
            }
            Divider()
            Entry("Backup file", sub = if (busy) "Restoring…" else "Everything, as saved", tag = "restore-file") {
                if (!busy) opening.launch(arrayOf("*/*"))
            }
            Divider()
            Entry("Recovery words", sub = RESTORE_WORDS, tag = "restore-words") { if (!busy) typing = true }
            return@Sheet
        }
        val words = parsePhrase(text).words
        val shown = found
        val chosen = folder
        val birthday = born.trim().takeIf { it.isNotEmpty() }?.toUIntOrNull()
        val badBirthday = born.isNotBlank() && (birthday == null || birthday == 0u)
        if (shown != null && (fromSystem || chosen != null)) {
            Say("Your backup of ${at(shown.madeAt.toLong())}: everything as it was then.")
            if (fromSystem) Say("The phone's own backup holds it, brought back with the app.")
            if (shown.newerUnusable > 0u) {
                Problem(
                    "${shown.newerUnusable} newer backups there are incomplete, perhaps still syncing. " +
                        "Wait for the sync to finish, or restore this older one.",
                )
            }
            if (shown.writers > 1u) {
                Problem(
                    "Backups of ${shown.writers} phones are in this folder: this is the newest, " +
                        "not necessarily the one holding the most.",
                )
            }
            Say(ONE_COPY)
            error?.let { Problem(it) }
            BigButton(
                if (busy) "Restoring…" else "Restore",
                Modifier.fillMaxWidth().testTag("restore"),
                enabled = !busy,
            ) {
                run {
                    if (chosen != null && !fromSystem) {
                        engine.restoreFolder(chosen, words, shown.generation)
                    } else {
                        engine.restoreSystem(words, shown.generation)
                    }
                }
            }
            if (fromSystem) {
                Spacer(Modifier.height(8.dp))
                BigButton("Restore keys only", Modifier.fillMaxWidth().testTag("restore-keys"), quiet = true, enabled = !busy) {
                    run { engine.restorePhrase(words, birthday) }
                }
            }
            return@Sheet
        }
        Say(
            if (chosen != null) {
                "Your recovery words open the backups in the folder."
            } else {
                "Brings back your keys and onchain coins, then looks for a backup of your notes at your hubs. Finding coins can take hours."
            },
        )
        OutlinedTextField(
            value = text,
            onValueChange = { v ->
                // The copied words come with a `birthday BLOCK` line: it fills the birthday, the field keeps the words.
                val pasted = parsePhrase(v)
                if (pasted.birthday != null) {
                    born = pasted.birthday.toString()
                    text = pasted.words.joinToString(" ")
                } else {
                    text = v
                }
                error = null
            },
            modifier = Modifier.fillMaxWidth().height(160.dp).testTag("phrase"),
            label = { Text("$PHRASE_WORDS words") },
            supportingText = { Text("${words.size} of $PHRASE_WORDS") },
            isError = words.size > PHRASE_WORDS,
            keyboardOptions = KeyboardOptions(
                capitalization = KeyboardCapitalization.None,
                autoCorrectEnabled = false,
                keyboardType = KeyboardType.Password,
            ),
            shape = RoundedCornerShape(14.dp),
        )
        if (chosen != null) {
            error?.let { Problem(it) }
            Spacer(Modifier.height(12.dp))
            BigButton(
                if (busy) "Looking…" else "Find backup",
                Modifier.fillMaxWidth().testTag("find-backup"),
                enabled = !busy && words.size == PHRASE_WORDS,
            ) {
                run {
                    engine.findFolderBackup(chosen, words).mapCatching {
                        found = it ?: throw IllegalStateException("No backup of these words there, on this network.")
                    }
                }
            }
            return@Sheet
        }
        Spacer(Modifier.height(8.dp))
        OutlinedTextField(
            value = born,
            onValueChange = { v -> born = v.filter(Char::isDigit); error = null },
            modifier = Modifier.fillMaxWidth().testTag("restore-birthday"),
            label = { Text("Wallet birthday (optional)") },
            supportingText = {
                Text(if (badBirthday) "A block number" else "The block written with the words. Empty: looks through all of Bitcoin.")
            },
            isError = badBirthday,
            singleLine = true,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
            shape = RoundedCornerShape(14.dp),
        )
        error?.let { Problem(it) }
        Spacer(Modifier.height(12.dp))
        BigButton(
            if (busy) "Restoring…" else "Restore",
            Modifier.fillMaxWidth().testTag("restore"),
            enabled = !busy && words.size == PHRASE_WORDS && !badBirthday,
        ) {
            run {
                // The phone's own backup first: it holds more than the keys.
                engine.findSystemBackup(words).mapCatching { system ->
                    if (system != null) {
                        found = system
                        fromSystem = true
                    } else {
                        engine.restorePhrase(words, birthday).getOrThrow()
                    }
                }
            }
        }
    }
}

/** Advanced: look through Bitcoin again, after a yes. */
@Composable
internal fun ResetChain(engine: Engine) {
    val scope = rememberCoroutineScope()
    var asking by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    Entry("Reset chain state", tag = "reset-chain") { error = null; asking = true }
    if (!asking) return
    Sheet("Reset chain state?", dismiss = { asking = false }, dismissable = !busy) {
        Say("Looks through Bitcoin again for your payments, from the start. Nothing you hold is lost; it can take a while.")
        error?.let { Problem(it) }
        BigButton(if (busy) "Resetting…" else "Reset", Modifier.fillMaxWidth().testTag("reset"), enabled = !busy) {
            busy = true
            scope.launch {
                engine.resetChain().onSuccess { asking = false }.onFailure { error = explain(it) }
                busy = false
            }
        }
        Spacer(Modifier.height(12.dp))
        BigButton("Cancel", Modifier.fillMaxWidth(), quiet = true, enabled = !busy) { asking = false }
    }
}
