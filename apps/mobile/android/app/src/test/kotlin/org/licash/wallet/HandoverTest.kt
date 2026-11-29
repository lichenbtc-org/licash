package org.licash.wallet

import org.junit.Assert.assertEquals
import org.junit.Test

class HandoverTest {
    private val payment = """
        {"hub":"https://hub.example","keyset":"ab","signed":"cd","notes":["ef"],"unlock":"01"}
    """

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
}
