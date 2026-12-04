package org.licash.wallet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.LicashException

class HandoverTest {
    private val payment = """
        {"hub":"https://hub.example","keyset":"ab","signed":"cd","notes":["ef"],"unlock":"01"}
    """

    @Test
    fun an_export_file_is_named_after_its_hub_and_when() {
        val at = java.time.LocalDateTime.of(2026, 12, 4, 19, 14, 5)
        assertEquals(
            "licash-export-hub.example-20261204-191405.txt",
            exportName("https://hub.example/", at),
        )
        assertEquals("licash-export-127.0.0.1-38338-20261204-191405.txt", exportName("http://127.0.0.1:38338", at))
    }

    @Test
    fun a_payment_file_is_taken_as_its_json() {
        assertEquals(Handed.Payment(payment.trim()), handed(payment.toByteArray()))
    }

    @Test
    fun a_backup_is_told_apart_and_never_taken_as_a_payment() {
        // A tar archive, as the app's .licash backups are: "ustar" at 257.
        val tar = ByteArray(1024).also { "ustar".toByteArray().copyInto(it, 257) }
        assertEquals(Handed.Backup, handed(tar))
        assertEquals(Handed.Backup, handed(tar, more = true))
    }

    @Test
    fun anything_else_is_no_licash_file() {
        assertEquals(Handed.Other, handed("""{"name":"not a payment"}""".toByteArray()))
        assertEquals(Handed.Other, handed("hello".toByteArray()))
        assertEquals(Handed.Other, handed(ByteArray(0)))
        // More than a payment is.
        assertEquals(Handed.Other, handed(payment.toByteArray(), more = true))
    }

    @Test
    fun each_file_shared_is_new_and_those_of_a_day_before_deleted() {
        val dir = java.nio.file.Files.createTempDirectory("shares").toFile()
        try {
            val first = freshShare(dir, "licash-logs.txt").apply { writeText("first") }
            val second = freshShare(dir, "licash-logs.txt").apply { writeText("second") }
            // Never one path twice: the first shared still reads as shared.
            assertFalse(first.canonicalPath == second.canonicalPath)
            assertEquals("first", first.readText())
            assertEquals("licash-logs.txt", second.name)
            // A day later, the first goes as another is shared.
            first.parentFile!!.setLastModified(System.currentTimeMillis() - 25 * 60 * 60 * 1000L)
            freshShare(dir, "licash-logs.txt")
            assertFalse(first.exists())
            assertTrue(second.exists())
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun a_file_is_read_as_it_comes_up_to_what_a_payment_may_be() {
        // In pieces, as a provider may hand it.
        val trickled = object : java.io.InputStream() {
            val bytes = payment.toByteArray()
            var at = 0
            override fun read(): Int = if (at < bytes.size) bytes[at++].toInt() and 0xff else -1
            override fun read(b: ByteArray, off: Int, len: Int): Int =
                if (at >= bytes.size) -1 else read().also { b[off] = it.toByte() }.let { 1 }
        }
        assertEquals(Handed.Payment(payment.trim()), handed(trickled))
        // Past MOST_READ: more than a payment, never all read.
        var served = 0L
        val endless = object : java.io.InputStream() {
            override fun read(): Int = 0x20.also { served++ }
            override fun read(b: ByteArray, off: Int, len: Int): Int {
                b.fill(0x20, off, off + len)
                served += len
                return len
            }
        }
        assertEquals(Handed.Other, handed(endless))
        assertEquals(MOST_READ + 1L, served)
    }

    @Test
    fun a_payment_held_already_is_told_apart_from_a_failure() {
        // The wallet's words for it (licash-wallet's AlreadyReceived), as the core passes them on.
        assertTrue(alreadyReceived(LicashException.Invalid("the payment is received already")))
        assertFalse(alreadyReceived(LicashException.Invalid("not a payment")))
        assertFalse(alreadyReceived(LicashException.Unavailable("received already, the hub said")))
        assertFalse(alreadyReceived(IllegalStateException("received already")))
        // Said as nothing gone wrong.
        assertFalse(ALREADY_RECEIVED.contains("couldn't", ignoreCase = true))
    }
}
