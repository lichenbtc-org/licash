package org.licash.wallet

import java.io.ByteArrayInputStream
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.nio.file.Files
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

class FolderTest {
    private fun scratch(): File = Files.createTempDirectory("folder").toFile().apply { deleteOnExit() }

    @Test fun aListingPastTheMostIsRefusedReadingNoFurther() {
        assertEquals(listOf(2, 4, 6), atMost(3, sequenceOf(1, 2, 3)) { it * 2 })
        var read = 0
        val endless = generateSequence(0) { read += 1; it + 1 }
        try {
            atMost(MOST_BACKUP_FILES, endless) { it }
            fail("an endless listing was taken")
        } catch (_: IOException) {
        }
        assertTrue("read $read", read <= MOST_BACKUP_FILES)
    }

    @Test fun aStreamOfAtMostTheLimitIsCopiedWhole() {
        val to = File(scratch(), "a.lcb")
        val bytes = ByteArray(20_000) { it.toByte() }
        assertTrue(copyAtMost(ByteArrayInputStream(bytes), to, bytes.size.toLong()))
        assertArrayEquals(bytes, to.readBytes())
        assertTrue(copyAtMost(ByteArrayInputStream(ByteArray(0)), to, 0))
        assertTrue(to.exists() && to.length() == 0L)
    }

    @Test fun filesAreCopiedInLeavingRoomOnThePhone() {
        val gib = 1024L * 1024 * 1024
        assertEquals(64L, roomFor(10 * gib, 64))
        assertEquals(gib - KEEP_FREE, roomFor(gib, 10 * gib))
        assertEquals(0L, roomFor(KEEP_FREE / 2, 64))
    }

    @Test fun aStreamPastTheLimitLeavesNothing() {
        val to = File(scratch(), "a.lcb")
        val bytes = ByteArray(20_001)
        assertFalse(copyAtMost(ByteArrayInputStream(bytes), to, 20_000))
        assertFalse(to.exists())
    }

    @Test fun anEndlessStreamIsReadNoFurtherThanPastTheLimit() {
        val to = File(scratch(), "a.lcb")
        var read = 0L
        val endless = object : InputStream() {
            override fun read(): Int = 0
            override fun read(b: ByteArray, off: Int, len: Int): Int {
                read += len
                return len
            }
        }
        assertFalse(copyAtMost(endless, to, 1_000_000))
        assertFalse(to.exists())
        assertTrue("read $read", read <= 1_000_000 + DEFAULT_BUFFER_SIZE)
    }

    @Test fun onlyAPlainFileNameIsCopiedInAndNoPathOut() {
        val dir = scratch()
        assertEquals(File(dir, "a.lcb").canonicalFile, fileIn(dir, "a.lcb")?.canonicalFile)
        assertEquals(File(dir, "..a.lcb").canonicalFile, fileIn(dir, "..a.lcb")?.canonicalFile)
        for (name in listOf("", ".", "..", "../a.lcb", "../../a.lcb", "x/a.lcb", "/tmp/a.lcb", "x\\a.lcb", "a\u0000.lcb")) {
            assertNull(name, fileIn(dir, name))
        }
    }

    @Test fun aStreamFailingPartwayLeavesNothing() {
        val to = File(scratch(), "a.lcb")
        val failing = object : InputStream() {
            var given = 0
            override fun read(): Int = 0
            override fun read(b: ByteArray, off: Int, len: Int): Int {
                if (given++ > 0) throw IOException("gone")
                return len
            }
        }
        try {
            copyAtMost(failing, to, 1_000_000)
            fail("a failing stream copied")
        } catch (_: IOException) {
        }
        assertFalse(to.exists())
    }
}
