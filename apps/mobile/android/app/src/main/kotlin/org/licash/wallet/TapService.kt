package org.licash.wallet

import android.nfc.cardemulation.HostApduService
import android.os.Bundle

/**
 * The payee's phone presenting its offer over NFC ([tapAnswer]), while the
 * Receive screen shows a code with tapping on: else as if no such
 * application were here. Registered always; it reads memory only, so a
 * process gone presents nothing.
 */
class TapService : HostApduService() {
    override fun processCommandApdu(command: ByteArray, extras: Bundle?): ByteArray =
        tapAnswer(command, presented)

    override fun onDeactivated(reason: Int) {}

    companion object {
        /** What is presented now, if anything: the offer's bytes ([tapOffer]). */
        @Volatile
        var presented: ByteArray? = null
    }
}
