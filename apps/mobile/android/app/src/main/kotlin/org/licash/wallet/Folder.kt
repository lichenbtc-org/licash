package org.licash.wallet

import android.content.Context
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import java.io.File
import java.io.IOException
import java.io.InputStream

/**
 * A folder of a tree the user chose (Storage Access Framework), as far as
 * backups need one: its files listed, written whole, read, deleted. Each
 * call reaches the folder's provider: off the main thread.
 */
internal class Folder private constructor(
    private val context: Context,
    private val tree: Uri,
    private val id: String,
) {
    /** A file or folder in it. */
    data class Child(val name: String, val bytes: Long, val id: String, val dir: Boolean)

    private val resolver get() = context.contentResolver
    private val uri: Uri get() = DocumentsContract.buildDocumentUriUsingTree(tree, id)

    /** Its own name. */
    fun name(): String? = query(uri, 1).firstOrNull()?.name

    /**
     * What it holds: an error if more than `most`, the rest never read, as
     * a folder's provider may list without end.
     */
    fun children(most: Int = MOST_BACKUP_FILES): List<Child> =
        query(DocumentsContract.buildChildDocumentsUriUsingTree(tree, id), most)

    /** The folder `name` in it, if there. */
    fun find(name: String): Folder? =
        children().firstOrNull { it.dir && it.name == name }?.let { Folder(context, tree, it.id) }

    /** The folder `name` in it, made if not there. */
    fun dir(name: String): Folder = find(name) ?: run {
        val made = DocumentsContract.createDocument(resolver, uri, Document.MIME_TYPE_DIR, name)
            ?: throw IOException("the folder $name could not be made")
        Folder(context, tree, DocumentsContract.getDocumentId(made))
    }

    /**
     * `from` copied in as `name`, any file of that name replaced, and read
     * back as long as it: a file it could not write whole is an error.
     */
    fun write(name: String, from: File) {
        delete(name)
        val made = DocumentsContract.createDocument(resolver, uri, "application/octet-stream", name)
            ?: throw IOException("$name could not be made")
        val named = query(made, 1).firstOrNull()
        if (named?.name != name) {
            // The provider named it otherwise: no file of ours under another name.
            DocumentsContract.deleteDocument(resolver, made)
            throw IOException("the folder names files otherwise: ${named?.name}")
        }
        val out = resolver.openOutputStream(made, "w") ?: throw IOException("$name cannot be written")
        out.use { o -> from.inputStream().use { it.copyTo(o) } }
        val written = query(made, 1).firstOrNull()?.bytes
        if (written != null && written >= 0 && written != from.length()) {
            throw IOException("$name written in part: $written of ${from.length()} bytes")
        }
    }

    /**
     * The file `child` of it copied `to`, if it holds at most `most` bytes:
     * else nothing of it kept, and false. Its size as the provider tells it
     * is not trusted, only what it gives.
     */
    fun read(child: Child, to: File, most: Long): Boolean {
        if (child.bytes > most) return false
        val input = resolver.openInputStream(DocumentsContract.buildDocumentUriUsingTree(tree, child.id))
            ?: throw IOException("${child.name} cannot be read")
        return input.use { copyAtMost(it, to, most) }
    }

    /** Every file `name` in it deleted. */
    fun delete(name: String) {
        for (c in children()) {
            if (!c.dir && c.name == name) {
                DocumentsContract.deleteDocument(resolver, DocumentsContract.buildDocumentUriUsingTree(tree, c.id))
            }
        }
    }

    private fun query(of: Uri, most: Int): List<Child> {
        val columns = arrayOf(
            Document.COLUMN_DOCUMENT_ID,
            Document.COLUMN_DISPLAY_NAME,
            Document.COLUMN_SIZE,
            Document.COLUMN_MIME_TYPE,
        )
        val cursor = resolver.query(of, columns, null, null, null) ?: throw IOException("the folder cannot be read")
        return cursor.use { c ->
            atMost(most, generateSequence { if (c.moveToNext()) c else null }) {
                Child(
                    id = it.getString(0),
                    name = it.getString(1) ?: "",
                    bytes = if (it.isNull(2)) -1 else it.getLong(2),
                    dir = it.getString(3) == Document.MIME_TYPE_DIR,
                )
            }
        }
    }

    companion object {
        /** The folder the user chose, `tree`. */
        fun of(context: Context, tree: Uri): Folder =
            Folder(context, tree, DocumentsContract.getTreeDocumentId(tree))
    }
}

/**
 * The file `name` in `dir`, if `name`, as a folder's provider tells it, is
 * one plain file name: not empty, `.` or `..`, nor of a separator or a NUL,
 * and the file it names directly in `dir`. Else null: a provider naming a
 * file `../x` must not have it written outside `dir`.
 */
internal fun fileIn(dir: File, name: String): File? {
    if (name.isEmpty() || name == "." || name == ".." || name.any { it == '/' || it == '\\' || it == '\u0000' }) {
        return null
    }
    val file = File(dir, name)
    return file.takeIf { it.canonicalFile.parentFile == dir.canonicalFile }
}

/**
 * The most bytes a file of a folder may be copied in with, `most` at
 * most, `usable` bytes free where it goes: never less than [KEEP_FREE]
 * left free, whatever the folder holds.
 */
internal fun roomFor(usable: Long, most: Long): Long = minOf(most, (usable - KEEP_FREE).coerceAtLeast(0))

/** Bytes left free on the phone whatever a folder's files take ([roomFor]). */
internal const val KEEP_FREE = 256L * 1024 * 1024

/**
 * The most entries a folder may list for the app to look through it, to
 * back up into it, find in it, delete from it or restore from it: past it,
 * the folder is refused whole, and nothing in it deleted.
 */
internal const val MOST_BACKUP_FILES = 4096

/**
 * Each of `rows` made into what `each` makes of it, `most` at most: an
 * error past it, the rest never read.
 */
internal fun <R, T> atMost(most: Int, rows: Sequence<R>, each: (R) -> T): List<T> = buildList {
    for (row in rows) {
        if (size >= most) throw IOException("the folder holds more than $most files")
        add(each(row))
    }
}

/**
 * `input` copied `to`, if it holds at most `most` bytes: else, or failing,
 * nothing of it kept, and false. Never more than `most` bytes written,
 * whatever the stream holds.
 */
internal fun copyAtMost(input: InputStream, to: File, most: Long): Boolean {
    val buffer = ByteArray(DEFAULT_BUFFER_SIZE)
    var copied = 0L
    var whole = false
    try {
        to.outputStream().use { out ->
            while (true) {
                val n = input.read(buffer)
                if (n < 0) {
                    whole = true
                    break
                }
                copied += n
                if (copied > most) break
                out.write(buffer, 0, n)
            }
        }
    } finally {
        if (!whole) to.delete()
    }
    return whole
}
