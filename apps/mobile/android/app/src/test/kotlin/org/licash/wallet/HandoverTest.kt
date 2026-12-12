package org.licash.wallet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.LicashException
import java.io.ByteArrayInputStream
import java.io.InputStream
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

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

    private fun file(): () -> InputStream? = { ByteArrayInputStream(payment.toByteArray()) }

    /** Hands a normal file until the stuck opens of other tests are gone (they end once released). */
    private fun handedOnceFree(): Handed {
        val until = System.nanoTime() + TimeUnit.SECONDS.toNanos(10)
        while (System.nanoTime() < until) {
            handedAlone(file(), 5_000)?.let { return it }
            Thread.sleep(20)
        }
        throw AssertionError("the stuck opens were not freed")
    }

    @Test
    fun an_open_that_never_returns_does_not_hold_the_slot_past_its_deadline() {
        val never = CountDownLatch(1)
        try {
            val started = System.nanoTime()
            val held = handedAlone({ never.await(); null }, 200)
            assertEquals(Handed.Other, held)
            assertTrue(TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - started) < 5_000)
            assertEquals(Handed.Payment(payment.trim()), handedAlone(file(), 5_000))
        } finally {
            never.countDown()
        }
        assertEquals(Handed.Payment(payment.trim()), handedOnceFree())
    }

    @Test
    fun a_file_opened_after_its_deadline_is_closed_and_not_read() {
        val late = CountDownLatch(1)
        val closed = CountDownLatch(1)
        val read = AtomicBoolean(false)
        val input = object : InputStream() {
            override fun read(): Int = (-1).also { read.set(true) }
            override fun close() = closed.countDown()
        }
        assertEquals(Handed.Other, handedAlone({ late.await(); input }, 100))
        late.countDown()
        assertTrue(closed.await(5, TimeUnit.SECONDS))
        assertFalse(read.get())
    }

    @Test
    fun a_read_that_stalls_is_closed_at_its_deadline() {
        val closed = CountDownLatch(1)
        val stalled = object : InputStream() {
            override fun read(): Int {
                closed.await()
                return -1
            }
            override fun close() = closed.countDown()
        }
        assertEquals(Handed.Other, handedAlone({ stalled }, 100))
        assertTrue(closed.await(5, TimeUnit.SECONDS))
        assertEquals(Handed.Payment(payment.trim()), handedOnceFree())
    }

    @Test
    fun opens_left_stuck_are_few_and_the_next_is_refused() {
        val never = CountDownLatch(1)
        try {
            val answers = (1..6).map { handedAlone({ never.await(); null }, 50) }
            assertEquals(4, answers.count { it == Handed.Other })
            assertEquals(listOf(null, null), answers.takeLast(2))
            assertEquals(null, handedAlone(file(), 5_000))
        } finally {
            never.countDown()
        }
        assertEquals(Handed.Payment(payment.trim()), handedOnceFree())
    }

    @Test
    fun a_failed_open_is_thrown_to_the_caller() {
        val failed = runCatching { handedAlone({ throw java.io.FileNotFoundException("gone") }, 5_000) }
        assertTrue(failed.exceptionOrNull() is java.io.FileNotFoundException)
        assertEquals(Handed.Payment(payment.trim()), handedOnceFree())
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
