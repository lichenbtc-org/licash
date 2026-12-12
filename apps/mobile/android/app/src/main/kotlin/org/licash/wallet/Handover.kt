package org.licash.wallet

import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Parcelable
import androidx.core.content.FileProvider
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream
import java.util.UUID
import java.util.concurrent.CompletableFuture
import java.util.concurrent.ExecutionException
import java.util.concurrent.Semaphore
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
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

/** How long a file handed to the app is opened and read at most: its provider stalling, it is no file. */
internal const val READ_MS = 10_000L

/** The most opens and reads left running past their deadline: a provider that never answers holds a thread each. */
private const val MOST_STUCK = 4

/** One file handed to the app read at a time: the others while it is, left ([handedAlone]). */
private val reading = Semaphore(1)

/** The threads opening or reading a file, each held until it ends, whether or not anyone still waits on it. */
private val workers = Semaphore(MOST_STUCK)

/**
 * What the file at `uri` holds, if no other is being read: null while one
 * is, or while [MOST_STUCK] opens of files are stuck. Any app may hand the
 * app files, as many as it likes, of providers that never answer: one read
 * at a time, for at most [READ_MS], holds what they take of the app.
 */
internal fun handedAlone(resolver: ContentResolver, uri: Uri): Handed? =
    handedAlone({ resolver.openInputStream(uri) }, READ_MS)

/** [handedAlone] of a file `open` opens, waited for at most `deadlineMs`. */
internal fun handedAlone(open: () -> InputStream?, deadlineMs: Long): Handed? {
    if (!reading.tryAcquire()) return null
    try {
        return readWithin(open, deadlineMs)
    } finally {
        reading.release()
    }
}

/** What the file at `uri` holds, waited for at most [READ_MS]: none if its read cannot start, as one stuck. */
internal fun handedWithin(resolver: ContentResolver, uri: Uri): Handed =
    readWithin({ resolver.openInputStream(uri) }, READ_MS) ?: Handed.Other

/**
 * What the file `open` opens holds, opened and read on a thread of its own
 * that `deadlineMs` after is no longer waited for: [Handed.Other] then, its
 * file closed when it is opened and a late answer dropped. Android has no
 * way to abort an open, so a thread whose provider never answers is left
 * until it does. Null if [MOST_STUCK] are left already.
 */
private fun readWithin(open: () -> InputStream?, deadlineMs: Long): Handed? {
    if (!workers.tryAcquire()) return null
    val answer = CompletableFuture<Handed>()
    val opened = AtomicReference<InputStream?>()
    val given = AtomicBoolean(false)
    try {
        Thread({
            try {
                val input = open()
                if (input == null) {
                    answer.complete(Handed.Other)
                } else {
                    opened.set(input)
                    if (given.get()) runCatching { input.close() } else answer.complete(input.use { handed(it) })
                }
            } catch (e: Throwable) {
                answer.completeExceptionally(e)
            } finally {
                workers.release()
            }
        }, "file-read").apply { isDaemon = true }.start()
    } catch (e: Throwable) {
        workers.release()
        throw e
    }
    try {
        return answer.get(deadlineMs, TimeUnit.MILLISECONDS)
    } catch (e: TimeoutException) {
        // Closed from here, a read blocked on it fails at once; one not yet opened closes it as it is.
        given.set(true)
        opened.get()?.let { runCatching { it.close() } }
        return Handed.Other
    } catch (e: ExecutionException) {
        throw e.cause ?: e
    }
}

/** What `input` holds, read up to [MOST_READ] bytes and one more, as they come. */
internal fun handed(input: InputStream): Handed {
    val head = ByteArrayOutputStream()
    val chunk = ByteArray(8 * 1024)
    while (head.size() <= MOST_READ) {
        val n = input.read(chunk, 0, minOf(chunk.size, MOST_READ + 1 - head.size()))
        if (n < 0) break
        head.write(chunk, 0, n)
    }
    val bytes = head.toByteArray()
    val more = bytes.size > MOST_READ
    return handed(if (more) bytes.copyOf(MOST_READ) else bytes, more = more)
}

/**
 * The file a `VIEW` or `SEND` intent hands the app, if one: none of an
 * intent whose extras are malformed or of another type, as any app may
 * send one.
 */
internal fun fileOf(intent: Intent): Uri? = runCatching {
    when (intent.action) {
        Intent.ACTION_VIEW -> intent.data?.takeIf { it.scheme == ContentResolver.SCHEME_CONTENT }
        Intent.ACTION_SEND -> streamOf(intent)
        else -> null
    }
}.getOrNull()

private fun streamOf(intent: Intent): Uri? =
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
    } else {
        @Suppress("DEPRECATION")
        intent.getParcelableExtra<Parcelable>(Intent.EXTRA_STREAM) as? Uri
    }

/**
 * A new file named `name` to share from `dir`, in a folder of its own no
 * other share was ever in, those shared a day before deleted. An app
 * shared a file with may keep reading it as long as its grant lasts:
 * never one shared after it, written over the same path.
 */
internal fun freshShare(dir: File, name: String, now: Long = System.currentTimeMillis()): File {
    dir.mkdirs()
    dir.listFiles()?.filter { it.lastModified() < now - KEPT_MS }?.forEach { it.deleteRecursively() }
    val own = File(dir, UUID.randomUUID().toString()).apply { mkdirs() }
    return File(own, name)
}

/**
 * A chooser sharing `payment` as a `.licash` file in the app's cache,
 * those shared a day before deleted.
 */
fun sharePayment(context: Context, payment: String): Intent {
    val stamp = LocalDateTime.now().format(DateTimeFormatter.ofPattern("yyyyMMdd-HHmmss"))
    val file = freshShare(File(context.cacheDir, "payments"), "licash-payment-$stamp.licash")
        .apply { writeText(payment) }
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
    val file = freshShare(File(context.cacheDir, "details"), "$name.json").apply { writeText(json) }
    val uri = FileProvider.getUriForFile(context, "${context.packageName}.files", file)
    val send = Intent(Intent.ACTION_SEND).apply {
        type = "application/json"
        putExtra(Intent.EXTRA_STREAM, uri)
        putExtra(Intent.EXTRA_SUBJECT, "Licash payment details")
        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    }
    return Intent.createChooser(send, "Export as JSON")
}

/**
 * The name of the file exporting the notes at `hub` to a recovery device:
 * its host, in characters any file system takes, and when.
 */
internal fun exportName(hub: String, now: LocalDateTime): String {
    val place = host(hub).replace(Regex("[^A-Za-z0-9.-]"), "-")
    return "licash-export-$place-${now.format(DateTimeFormatter.ofPattern("yyyyMMdd-HHmmss"))}.txt"
}

/**
 * A chooser sharing `export`, the notes at `hub` sealed to a recovery
 * device, as a text file in the app's cache, those shared a day before
 * deleted: as text, some megabytes of it are too large to hand to another
 * app, or to the clipboard. Written here, off the main thread.
 */
fun shareExport(context: Context, export: String, hub: String): Intent {
    val file = freshShare(File(context.cacheDir, "exports"), exportName(hub, LocalDateTime.now()))
        .apply { writeText(export) }
    val uri = FileProvider.getUriForFile(context, "${context.packageName}.files", file)
    val send = Intent(Intent.ACTION_SEND).apply {
        type = "text/plain"
        putExtra(Intent.EXTRA_STREAM, uri)
        putExtra(Intent.EXTRA_SUBJECT, "Licash export")
        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    }
    return Intent.createChooser(send, "Send to your recovery device")
}

/** A chooser sharing `payment` as text, for where a file can't go. */
fun sharePaymentText(payment: String): Intent =
    Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, payment), null)
