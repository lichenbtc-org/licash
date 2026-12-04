package org.licash.wallet

import java.nio.ByteBuffer
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.UUID
import javax.crypto.Cipher
import javax.crypto.Mac
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

/*
 * Tapping phones to pay (experimental, off unless turned on in advanced
 * settings): the payee's phone, showing its Licash code, presents it over
 * NFC as a card would ([TapService]), with a session's secret; the payer's
 * reads it as it would scan it, pays as it would, reviewed first, then
 * hands the payment over by Bluetooth (Android 12 and later), sealed with
 * that secret, the payee's phone taking it and saying so. The mailbox or
 * the hub still delivers it as ever: Bluetooth is a quicker way only,
 * whose failure loses nothing. The secret keeps the payment private from
 * anyone listening, and proves the payee's answer: only a payment the
 * wallet takes is money, whoever hands it over.
 *
 * What decides anything is here, pure, tested on the JVM: the radios'
 * glue is in [TapService] and [TapBle].
 */

/** The NFC application the payee's phone answers as: proprietary (F0), "LICASH", version 1. */
val TAP_AID: ByteArray = byteArrayOf(0xF0.toByte(), 0x4C, 0x49, 0x43, 0x41, 0x53, 0x48, 0x01)

/** The most of a payment handed over by Bluetooth, sealed. */
const val TAP_MOST = 64 * 1024

/** What the payee says of a payment handed over ([tapAck]). */
object TapStatus {
    const val FAILED = 0
    const val TAKEN = 1
    const val ALREADY = 2

    /** Whether the payee has it: taken now, or before. */
    fun delivered(status: Int?): Boolean = status == TAKEN || status == ALREADY
}

private const val LABEL = "licash-tap-1"
private const val BLE_LINE = "ble1:"
private val random = SecureRandom()

/**
 * A session of the payee's: `sid` (8 bytes) names it in the Bluetooth
 * service it offers, `secret` (32) seals what is handed over and proves
 * the answer. Kept in memory only, one payment each.
 */
class TapSession(val sid: ByteArray, val secret: ByteArray) {
    init {
        require(sid.size == 8 && secret.size == 32)
    }

    /** The Bluetooth service of this session: a fixed prefix, then `sid`. */
    val service: UUID get() = UUID(PREFIX, ByteBuffer.wrap(sid).long)

    internal val sealing get() = SecretKeySpec(hmac(secret, "$LABEL/enc".toByteArray()), "AES")
    internal val acking get() = hmac(secret, "$LABEL/ack".toByteArray())

    companion object {
        /** "licash01", the first half of each session's service. */
        private const val PREFIX = 0x6c69636173683031L

        fun fresh(): TapSession = TapSession(ByteArray(8).also(random::nextBytes), ByteArray(32).also(random::nextBytes))
    }
}

/** What a tap read: the code to pay, and the session to hand the payment over in, if offered. */
data class Tapped(val code: String, val session: TapSession?)

/** What the payee presents: `code`, then the session if Bluetooth is offered, a line each. */
fun tapOffer(code: String, session: TapSession?): String =
    listOfNotNull(code.trim(), session?.let { BLE_LINE + hex(it.sid) + hex(it.secret) }).joinToString("\n")

/**
 * What a payee presented, strictly: a code first, then lines of what it
 * offers, those not known passed over, a session only as written.
 */
fun tapped(offer: String): Tapped? {
    val lines = offer.lines().map { it.trim() }
    val code = lines.firstOrNull()?.takeIf { it.isNotEmpty() && ' ' !in it } ?: return null
    val ble = lines.drop(1).firstOrNull { it.startsWith(BLE_LINE) }?.removePrefix(BLE_LINE)
    val bytes = ble?.takeIf { it.length == 80 }?.let(::unhex)
    return Tapped(code, bytes?.let { TapSession(it.copyOfRange(0, 8), it.copyOfRange(8, 40)) })
}

/** `json` sealed for the payee of `session`: a nonce, then AES-GCM of it. */
fun tapSeal(session: TapSession, json: String): ByteArray {
    val nonce = ByteArray(12).also(random::nextBytes)
    val cipher = Cipher.getInstance("AES/GCM/NoPadding")
    cipher.init(Cipher.ENCRYPT_MODE, session.sealing, GCMParameterSpec(128, nonce))
    cipher.updateAAD(aad(session))
    return nonce + cipher.doFinal(json.toByteArray())
}

/** What `blob` seals for `session`, if it does: else none, as from anyone else. */
fun tapOpen(session: TapSession, blob: ByteArray): String? = runCatching {
    require(blob.size > 12 + 16)
    val cipher = Cipher.getInstance("AES/GCM/NoPadding")
    cipher.init(Cipher.DECRYPT_MODE, session.sealing, GCMParameterSpec(128, blob, 0, 12))
    cipher.updateAAD(aad(session))
    String(cipher.doFinal(blob, 12, blob.size - 12))
}.getOrNull()

/** The payee's answer to `blob`: its status, proved with the session's secret (17 bytes). */
fun tapAck(session: TapSession, status: Int, blob: ByteArray): ByteArray {
    val proof = hmac(session.acking, session.sid + byteArrayOf(status.toByte()) + sha256(blob))
    return byteArrayOf(status.toByte()) + proof.copyOf(16)
}

/** The status `ack` proves for `blob`, if it does. */
fun tapAcked(session: TapSession, ack: ByteArray, blob: ByteArray): Int? {
    if (ack.size != 17) return null
    val status = ack[0].toInt()
    return status.takeIf { MessageDigest.isEqual(tapAck(session, status, blob), ack) }
}

/** `blob` in frames of at most `size` bytes: its length first (4 bytes), then its parts. */
fun tapFrames(blob: ByteArray, size: Int): List<ByteArray> {
    require(size >= 4)
    return listOf(ByteBuffer.allocate(4).putInt(blob.size).array()) +
        (blob.indices step size).map { blob.copyOfRange(it, minOf(it + size, blob.size)) }
}

/**
 * Frames as [tapFrames] makes them, put together again; at most
 * [TAP_MOST]. Anyone nearby may write them, before anything is checked:
 * each is copied once into a buffer of the length said, never the whole
 * again, and an empty one is refused.
 */
class TapAssembly {
    private var got: ByteArray? = null
    private var filled = 0

    /** The blob once whole, else none yet; an error if more than said or allowed. */
    fun add(frame: ByteArray): ByteArray? {
        val got = got ?: run {
            require(frame.size == 4) { "no length first" }
            val want = ByteBuffer.wrap(frame).int
            require(want in 1..TAP_MOST) { "too large" }
            got = ByteArray(want)
            return null
        }
        require(frame.isNotEmpty()) { "empty frame" }
        require(filled + frame.size <= got.size) { "more than said" }
        frame.copyInto(got, filled)
        filled += frame.size
        return got.takeIf { filled == it.size }
    }
}

/** The status words of an answer to a command. */
private val OK = byteArrayOf(0x90.toByte(), 0x00)
private val NOT_FOUND = byteArrayOf(0x6A, 0x82.toByte())
private val UNKNOWN = byteArrayOf(0x6D, 0x00)

/** The most of the offer read at once. */
private const val READ_MOST = 240

/**
 * The payee's phone's answer to `command`, presenting `offer` if any: to
 * SELECT of [TAP_AID], its length (2 bytes); to READ BINARY at an offset,
 * that part of it. With none, as if no such application were here.
 */
fun tapAnswer(command: ByteArray, offer: ByteArray?): ByteArray {
    if (command.size < 4) return UNKNOWN
    return when {
        command[1] == 0xA4.toByte() -> {
            val aid = command.drop(5).take(TAP_AID.size).toByteArray()
            if (offer == null || !aid.contentEquals(TAP_AID)) NOT_FOUND
            else byteArrayOf((offer.size shr 8).toByte(), offer.size.toByte()) + OK
        }
        command[1] == 0xB0.toByte() && offer != null -> {
            val at = (command[2].toInt() and 0xFF shl 8) or (command[3].toInt() and 0xFF)
            if (at > offer.size) NOT_FOUND else offer.copyOfRange(at, minOf(at + READ_MOST, offer.size)) + OK
        }
        else -> UNKNOWN
    }
}

/** The payer's reading of the offer through `transceive`, as [tapAnswer] answers: none if not offered. */
fun tapRead(transceive: (ByteArray) -> ByteArray): String? {
    val select = byteArrayOf(0x00, 0xA4.toByte(), 0x04, 0x00, TAP_AID.size.toByte()) + TAP_AID + byteArrayOf(0x00)
    val selected = transceive(select)
    if (!ok(selected) || selected.size != 4) return null
    val size = (selected[0].toInt() and 0xFF shl 8) or (selected[1].toInt() and 0xFF)
    var offer = ByteArray(0)
    while (offer.size < size) {
        val at = offer.size
        val read = transceive(byteArrayOf(0x00, 0xB0.toByte(), (at shr 8).toByte(), at.toByte(), READ_MOST.toByte()))
        if (!ok(read) || read.size == 2) return null
        offer += read.copyOf(read.size - 2)
    }
    return String(offer.copyOf(size))
}

private fun ok(answer: ByteArray) =
    answer.size >= 2 && answer.copyOfRange(answer.size - 2, answer.size).contentEquals(OK)

private fun aad(session: TapSession) = LABEL.toByteArray() + session.sid

private fun hmac(key: ByteArray, data: ByteArray): ByteArray =
    Mac.getInstance("HmacSHA256").apply { init(SecretKeySpec(key, "HmacSHA256")) }.doFinal(data)

private fun sha256(data: ByteArray): ByteArray = MessageDigest.getInstance("SHA-256").digest(data)

private fun hex(bytes: ByteArray) = bytes.joinToString("") { "%02x".format(it) }

private fun unhex(text: String): ByteArray? =
    if (text.length % 2 != 0 || text.any { it.lowercaseChar() !in "0123456789abcdef" }) null
    else text.chunked(2).map { it.toInt(16).toByte() }.toByteArray()
