package org.licash.wallet

import android.app.Application

class LicashApp : Application() {
    /** The one wallet engine, for every screen. */
    val engine: Engine by lazy { Engine(this) }

    /** Whether to ask for the phone's screen lock before the app shows. */
    internal val lock: AppLock by lazy { appLock(this) }
}
