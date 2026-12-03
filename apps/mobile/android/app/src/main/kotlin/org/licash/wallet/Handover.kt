package org.licash.wallet

import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.core.content.FileProvider
import java.io.File
import java.io.InputStream
import java.time.LocalDateTime
import java.time.format.DateTimeFormatter

/**
 * A payment handed over as a file: its JSON as is, plain text, in a file
 * named `.licash` of this type, which the app opens (as it does one sent
 * as any file or JSON, told apart by what it holds: [handed]).
 */
const val PAYMENT_TYPE = "application/vnd.licash.payment+json"

/** The most of a file read: a payment is some kilobytes. */
internal const val MOST_READ = 1 shl 20

/** How long a payment file shared stays in the cache: read by then. */
private const val KEPT_MS = 24 * 60 * 60 * 1000L

/** What a file handed to the app holds ([handed]). */
sealed interface Handed {
    /** A payment: taken as one pasted is. */
    data class Payment(val json: String) : Handed

    /** A backup of a wallet: restored only when setting up, as asked, never by opening it. */
    data object Backup : Handed

    data object Other : Handed
}

/** What [Handed.Backup] and [Handed.Other] say, opened. */
internal const val BACKUP_OPENED =
    "That's a wallet backup: it is never restored by opening it. To restore it, choose Restore a wallet when setting up the app."
internal const val NOT_LICASH = "Not a Licash file: it holds no payment."

/** Said of a payment handed over that the wallet holds already: nothing went wrong. */
internal const val ALREADY_RECEIVED = "This payment is in your wallet already, as delivered before. Nothing more to do."

/**
 * Whether `e`, from taking a payment, says the wallet holds it already:
 * the wallet's own words for it (licash-wallet's `AlreadyReceived`), the
 * one place they are read.
 */
fun alreadyReceived(e: Throwable): Boolean =
    (e as? org.licash.core.LicashException.Invalid)?.reason?.contains("received already") == true

/**
 * What `head`, the start of a file of at most [MOST_READ] bytes (more is
 * more than a payment), holds: a tar archive is a backup (the app's
 * `.licash` backups are), JSON of a payment's parts a payment, which the
 * wallet checks as it takes it.
 */
internal fun handed(head: ByteArray, more: Boolean = false): Handed {
    if (head.size > 262 && String(head, 257, 5, Charsets.US_ASCII) == "ustar") return Handed.Backup
    if (more) return Handed.Other
    val text = head.toString(Charsets.UTF_8).trim()
    val parts = listOf("\"hub\"", "\"signed\"", "\"notes\"", "\"unlock\"")
    return if (text.startsWith("{") && parts.all { it in text }) Handed.Payment(text) else Handed.Other
}

/** What the file at `uri` holds, read on the caller's thread. */
internal fun handed(resolver: ContentResolver, uri: Uri): Handed {
    val input: InputStream = resolver.openInputStream(uri) ?: return Handed.Other
    return input.use {
        val head = ByteArray(MOST_READ)
        var read = 0
        while (read < head.size) {
            val n = it.read(head, read, head.size - read)
            if (n < 0) break
            read += n
        }
        handed(head.copyOf(read), more = read == head.size && it.read() != -1)
    }
}

/** The file a `VIEW` or `SEND` intent hands the app, if one. */
@Suppress("DEPRECATION")
internal fun fileOf(intent: Intent): Uri? = when (intent.action) {
    Intent.ACTION_VIEW -> intent.data?.takeIf { it.scheme == ContentResolver.SCHEME_CONTENT }
    Intent.ACTION_SEND -> intent.getParcelableExtra(Intent.EXTRA_STREAM)
    else -> null
}

/**
 * A chooser sharing `payment` as a `.licash` file in the app's cache,
 * those shared a day before deleted.
 */
fun sharePayment(context: Context, payment: String): Intent {
    val dir = File(context.cacheDir, "payments").apply { mkdirs() }
    val old = System.currentTimeMillis() - KEPT_MS
    dir.listFiles()?.filter { it.lastModified() < old }?.forEach { it.delete() }
    val stamp = LocalDateTime.now().format(DateTimeFormatter.ofPattern("yyyyMMdd-HHmmss"))
    val file = File(dir, "licash-payment-$stamp.licash").apply { writeText(payment) }
    val uri = FileProvider.getUriForFile(context, "${context.packageName}.files", file)
    val send = Intent(Intent.ACTION_SEND).apply {
        type = PAYMENT_TYPE
        putExtra(Intent.EXTRA_STREAM, uri)
        putExtra(Intent.EXTRA_SUBJECT, "Licash payment")
        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    }
    return Intent.createChooser(send, "Hand over the payment")
}

/**
 * A chooser sharing `json`, a line of the history in full for debugging,
 * as a `.json` file in the app's cache named `name`, those shared a day
 * before deleted.
 */
fun shareDetails(context: Context, json: String, name: String): Intent {
    val dir = File(context.cacheDir, "details").apply { mkdirs() }
    val old = System.currentTimeMillis() - KEPT_MS
    dir.listFiles()?.filter { it.lastModified() < old }?.forEach { it.delete() }
    val file = File(dir, "$name.json").apply { writeText(json) }
    val uri = FileProvider.getUriForFile(context, "${context.packageName}.files", file)
    val send = Intent(Intent.ACTION_SEND).apply {
        type = "application/json"
        putExtra(Intent.EXTRA_STREAM, uri)
        putExtra(Intent.EXTRA_SUBJECT, "Licash payment details")
        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    }
    return Intent.createChooser(send, "Export as JSON")
}

/** A chooser sharing `payment` as text, for where a file can't go. */
fun sharePaymentText(payment: String): Intent =
    Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, payment), null)
