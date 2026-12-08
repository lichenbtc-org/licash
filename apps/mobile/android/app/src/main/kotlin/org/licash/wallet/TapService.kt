package org.licash.wallet

import android.nfc.cardemulation.HostApduService
import android.os.Bundle

/**
 * The sender's phone presenting a bearer note over NFC as a Type 4 Tag
 * ([Type4Tag]), while a waiting note is shown with tapping on: else as if
 * no such application were here. Registered always; it reads memory only,
 * so a process gone presents nothing.
 */
class TapService : HostApduService() {
    override fun processCommandApdu(command: ByteArray, extras: Bundle?): ByteArray =
        presented?.answer(command) ?: byteArrayOf(0x6A, 0x82.toByte())

    override fun onDeactivated(reason: Int) {
        presented?.deactivated()
    }

    companion object {
        /** The tag presented now, if any: a bearer note's text ([ndefUri]). */
        @Volatile
        var presented: Type4Tag? = null
    }
}
