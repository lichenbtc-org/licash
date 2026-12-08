package org.licash.wallet

/*
 * Tapping phones to send (experimental, off unless turned on in advanced
 * settings): the sender's phone, showing a waiting bearer note with tapping
 * turned on, presents it over NFC as a read-only NFC Forum Type 4 Tag
 * ([TapService]), its text in one NDEF record. Any phone reading tags
 * reads it so, and so does a browser with Web NFC. The taker's phone, on
 * Send, reads it as it would scan it, then reviews it and takes it as any
 * bearer note.
 *
 * Whoever reads it can take the money, as whoever sees its QR code can:
 * so it is presented only while the note is shown, the phone unlocked, for
 * 5 minutes at most, and until read once. Nothing goes through a hub's
 * inbox or a mailbox, and no radio but NFC is used.
 *
 * What decides anything is here, pure, tested on the JVM: the radio's glue
 * is in [TapService].
 */

/** The NFC Forum's NDEF Tag Application, as a Type 4 Tag is selected. */
private val NDEF_AID = byteArrayOf(0xD2.toByte(), 0x76, 0x00, 0x00, 0x85.toByte(), 0x01, 0x01)

/** The file ids of the capability container and of the NDEF file. */
private const val CC_FILE = 0xE103
private const val NDEF_FILE = 0xE104

/** The most of an NDEF file read at once: the MLe the tag says, and the reader's own limit. */
private const val MLE = 240

/** The most of a message a reader takes: far above a note's text, short of memory. */
private const val NDEF_MOST = 16 * 1024

/** The status words of an answer to a command. */
private val OK = byteArrayOf(0x90.toByte(), 0x00)
private val NOT_FOUND = byteArrayOf(0x6A, 0x82.toByte())
private val BAD_PARAMETERS = byteArrayOf(0x6A, 0x86.toByte())
private val BAD_OFFSET = byteArrayOf(0x6B, 0x00)
private val NOT_ALLOWED = byteArrayOf(0x69, 0x86.toByte())
private val BAD_LENGTH = byteArrayOf(0x67, 0x00)
private val BAD_CLASS = byteArrayOf(0x6E, 0x00)
private val UNKNOWN = byteArrayOf(0x6D, 0x00)

/**
 * An NDEF message of one record: a URI record with no prefix abbreviated,
 * `text` (trimmed) as it stands. A reader that takes it for a URI opens
 * it as one, and Licash reads what is in it, as scanned.
 */
fun ndefUri(text: String): ByteArray {
    val payload = byteArrayOf(0x00) + text.trim().toByteArray()
    val type = 0x55
    return if (payload.size < 256) {
        byteArrayOf(0xD1.toByte(), 0x01, payload.size.toByte(), type.toByte()) + payload
    } else {
        byteArrayOf(0xC1.toByte(), 0x01) + intBytes(payload.size) + byteArrayOf(type.toByte()) + payload
    }
}

/**
 * What an NDEF message says, strictly: the first URI record with no prefix
 * abbreviated, else the first Text record, as text, trimmed; none if the
 * message is malformed, cut short, chunked, or says nothing.
 */
fun ndefText(message: ByteArray): String? {
    val records = ndefRecords(message) ?: return null
    val uri = records.firstOrNull { it.tnf == 1 && it.type.contentEquals(byteArrayOf(0x55)) && it.payload.firstOrNull() == 0.toByte() }
    val text = uri?.let { String(it.payload, 1, it.payload.size - 1, Charsets.UTF_8) }
        ?: records.firstOrNull { it.tnf == 1 && it.type.contentEquals(byteArrayOf(0x54)) }?.let(::textOf)
    return text?.trim()?.takeIf { it.isNotEmpty() }
}

private class Record(val tnf: Int, val type: ByteArray, val payload: ByteArray)

/** The records of `message`, if it is whole, in one piece each, nothing after the last. */
private fun ndefRecords(message: ByteArray): List<Record>? {
    val records = mutableListOf<Record>()
    var at = 0
    while (true) {
        if (at >= message.size) return null
        val head = message[at++].toInt() and 0xFF
        val first = head and 0x80 != 0
        val last = head and 0x40 != 0
        val chunked = head and 0x20 != 0
        val short = head and 0x10 != 0
        val id = head and 0x08 != 0
        if (chunked || first != records.isEmpty()) return null
        if (at >= message.size) return null
        val typeLength = message[at++].toInt() and 0xFF
        val payloadLength: Long
        if (short) {
            if (at >= message.size) return null
            payloadLength = (message[at++].toInt() and 0xFF).toLong()
        } else {
            if (message.size - at < 4) return null
            payloadLength = intAt(message, at).toLong() and 0xFFFFFFFFL
            at += 4
        }
        var idLength = 0
        if (id) {
            if (at >= message.size) return null
            idLength = message[at++].toInt() and 0xFF
        }
        if (message.size - at < typeLength.toLong() + idLength + payloadLength) return null
        val type = message.copyOfRange(at, at + typeLength)
        at += typeLength + idLength
        val payload = message.copyOfRange(at, at + payloadLength.toInt())
        at += payloadLength.toInt()
        records += Record(head and 0x07, type, payload)
        if (last) return records.takeIf { at == message.size }
    }
}

/** A Text record's text: a status byte (UTF-16 if bit 7, the language's length below), the language, then the text. */
private fun textOf(record: Record): String? {
    val status = record.payload.firstOrNull()?.toInt()?.and(0xFF) ?: return null
    val from = 1 + (status and 0x3F)
    if (from > record.payload.size) return null
    val charset = if (status and 0x80 != 0) Charsets.UTF_16 else Charsets.UTF_8
    return String(record.payload, from, record.payload.size - from, charset)
}

/**
 * A phone answering as an NFC Forum Type 4 Tag (mapping version 2.0),
 * read-only, holding `message`: its commands as a reader sends them, the
 * NDEF application selected, then its capability container or its NDEF
 * file read. `read` is called once, the first time every byte of the NDEF
 * file has been returned. Anyone near may send any command, so nothing is
 * written, and what is not known is refused.
 */
class Type4Tag(message: ByteArray, private val read: () -> Unit) {
    private val ndef = byteArrayOf((message.size shr 8).toByte(), message.size.toByte()) + message
    private val cc = byteArrayOf(0x00, 0x0F, 0x20) + shortBytes(MLE) + shortBytes(0xFF) +
        byteArrayOf(0x04, 0x06) + shortBytes(NDEF_FILE) + shortBytes(ndef.size) + byteArrayOf(0x00, 0xFF.toByte())

    private var application = false
    private var file: ByteArray? = null
    private val returned = BooleanArray(ndef.size)
    private var unread = ndef.size
    private var told = false

    init {
        require(ndef.size <= 0x7FFF) { "too large" }
    }

    /** The answer to `command`. */
    @Synchronized
    fun answer(command: ByteArray): ByteArray {
        if (command.size < 4) return BAD_LENGTH
        if (command[0] != 0.toByte()) return BAD_CLASS
        val p1 = command[2].toInt() and 0xFF
        val p2 = command[3].toInt() and 0xFF
        return when (command[1].toInt() and 0xFF) {
            0xA4 -> select(command, p1, p2)
            0xB0 -> readBinary(command, p1, p2)
            else -> UNKNOWN
        }
    }

    /** The reader is gone: nothing stays selected. */
    @Synchronized
    fun deactivated() {
        application = false
        file = null
    }

    private fun select(command: ByteArray, p1: Int, p2: Int): ByteArray {
        if (command.size < 5) return BAD_LENGTH
        val lc = command[4].toInt() and 0xFF
        if (command.size < 5 + lc || command.size > 5 + lc + 1) return BAD_LENGTH
        val data = command.copyOfRange(5, 5 + lc)
        if (p1 == 0x04 && (p2 == 0x00 || p2 == 0x0C)) {
            file = null
            application = data.contentEquals(NDEF_AID)
            return if (application) OK else NOT_FOUND
        }
        if (p1 != 0x00 || (p2 != 0x00 && p2 != 0x0C)) return BAD_PARAMETERS
        if (!application || lc != 2) return NOT_FOUND
        file = when (((data[0].toInt() and 0xFF) shl 8) or (data[1].toInt() and 0xFF)) {
            CC_FILE -> cc
            NDEF_FILE -> ndef
            else -> return NOT_FOUND
        }
        return OK
    }

    private fun readBinary(command: ByteArray, p1: Int, p2: Int): ByteArray {
        if (command.size > 5) return BAD_LENGTH
        val file = file ?: return NOT_ALLOWED
        if (p1 and 0x80 != 0) return BAD_OFFSET
        val offset = (p1 shl 8) or p2
        if (offset > file.size) return BAD_OFFSET
        val asked = if (command.size == 5) (command[4].toInt() and 0xFF).let { if (it == 0) 256 else it } else 256
        val end = offset + minOf(asked, MLE, file.size - offset)
        if (file === ndef) {
            for (i in offset until end) if (!returned[i]) {
                returned[i] = true
                unread--
            }
            if (unread == 0 && !told) {
                told = true
                read()
            }
        }
        return file.copyOfRange(offset, end) + OK
    }
}

/**
 * The text a Type 4 Tag presents through `transceive`, as a reader reads
 * one, as [Type4Tag] answers: none if nothing is there, or anything is
 * not as a tag's should be.
 */
fun ndefRead(transceive: (ByteArray) -> ByteArray): String? {
    fun ask(vararg command: Int): ByteArray? {
        val answer = transceive(ByteArray(command.size) { command[it].toByte() })
        return if (answer.size >= 2 && answer.copyOfRange(answer.size - 2, answer.size).contentEquals(OK)) {
            answer.copyOf(answer.size - 2)
        } else {
            null
        }
    }

    ask(0x00, 0xA4, 0x04, 0x00, NDEF_AID.size, *NDEF_AID.map { it.toInt() and 0xFF }.toIntArray(), 0x00) ?: return null
    ask(0x00, 0xA4, 0x00, 0x0C, 0x02, CC_FILE shr 8, CC_FILE and 0xFF) ?: return null
    val cc = ask(0x00, 0xB0, 0x00, 0x00, 0x0F)?.takeIf { it.size == 15 } ?: return null
    if ((cc[2].toInt() and 0xF0) != 0x20) return null
    val mle = minOf(((cc[3].toInt() and 0xFF) shl 8) or (cc[4].toInt() and 0xFF), MLE)
    if (cc[7] != 0x04.toByte() || (cc[8].toInt() and 0xFF) < 6 || mle <= 0) return null
    val file = ((cc[9].toInt() and 0xFF) shl 8) or (cc[10].toInt() and 0xFF)
    val most = ((cc[11].toInt() and 0xFF) shl 8) or (cc[12].toInt() and 0xFF)
    ask(0x00, 0xA4, 0x00, 0x0C, 0x02, file shr 8, file and 0xFF) ?: return null
    val length = ask(0x00, 0xB0, 0x00, 0x00, 0x02)?.takeIf { it.size == 2 } ?: return null
    val size = ((length[0].toInt() and 0xFF) shl 8) or (length[1].toInt() and 0xFF)
    if (size == 0 || size > NDEF_MOST || size + 2 > most || size + 2 > 0x7FFF) return null
    var message = ByteArray(0)
    while (message.size < size) {
        val at = 2 + message.size
        val want = minOf(mle, size - message.size)
        val part = ask(0x00, 0xB0, at shr 8, at and 0xFF, want)?.takeIf { it.isNotEmpty() && it.size <= want } ?: return null
        message += part
    }
    return ndefText(message)
}

private fun shortBytes(n: Int) = byteArrayOf((n shr 8).toByte(), n.toByte())

private fun intBytes(n: Int) = byteArrayOf((n shr 24).toByte(), (n shr 16).toByte(), (n shr 8).toByte(), n.toByte())

private fun intAt(bytes: ByteArray, at: Int): Int =
    ((bytes[at].toInt() and 0xFF) shl 24) or ((bytes[at + 1].toInt() and 0xFF) shl 16) or
        ((bytes[at + 2].toInt() and 0xFF) shl 8) or (bytes[at + 3].toInt() and 0xFF)
