package org.licash.wallet

import android.app.Activity
import android.app.KeyguardManager
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.os.SystemClock
import androidx.activity.ComponentActivity
import androidx.activity.addCallback
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import org.licash.wallet.ui.BigButton
import org.licash.wallet.ui.LicashTheme
import org.licash.wallet.ui.Wordmark

/** How long the app may be out of sight before it asks again: a file picked or a code copied elsewhere asks nothing. */
internal const val LOCK_REST_MS = 60_000L

/**
 * Whether the app asks for the phone's screen lock before it shows: if its
 * owner turned that on (`on`) and the phone has one (`secure`), each time it
 * starts and after [LOCK_REST_MS] out of sight. What the wallet does out of
 * sight goes on, locked or not. Used on the main thread alone.
 */
internal class AppLock(private val on: () -> Boolean, private val secure: () -> Boolean, private val now: () -> Long) {
    private var open = false
    private var leftAt: Long? = null

    /** The app left the screen. */
    fun left() {
        leftAt = now()
    }

    /** The owner was just asked, and is. */
    fun opened() {
        open = true
        leftAt = null
    }

    /** Whether to ask, the app coming to the screen: from then until [opened]. */
    fun asks(): Boolean {
        if (leftAt?.let { now() - it >= LOCK_REST_MS } == true) open = false
        leftAt = null
        return closed()
    }

    /** Whether it is to stay out of sight. */
    fun closed(): Boolean = !open && on() && secure()
}

/** The app's [AppLock], told as the app leaves the screen. */
internal fun appLock(app: LicashApp): AppLock {
    val lock = AppLock({ app.engine.prefs.appLock }, { screenLocked(app) }, SystemClock::elapsedRealtime)
    ProcessLifecycleOwner.get().lifecycle.addObserver(object : DefaultLifecycleObserver {
        override fun onStop(owner: LifecycleOwner) = lock.left()
    })
    return lock
}

/** Whether the phone has a screen lock (a PIN, pattern or password) to ask for. */
internal fun screenLocked(context: Context): Boolean =
    context.getSystemService(KeyguardManager::class.java)?.isDeviceSecure == true

/**
 * Asks for the phone's screen lock with `launch`, saying `why`. Whether it
 * is asked: not on a phone with none, nor one with no screen to ask it on,
 * where refusing would keep the owner from her words.
 */
@Suppress("DEPRECATION") // The one way that asks for it alike on every Android from 8.
private fun askOwner(context: Context, why: String, launch: (Intent) -> Unit): Boolean {
    val ask = context.getSystemService(KeyguardManager::class.java)
        ?.createConfirmDeviceCredentialIntent("Licash", why) ?: return false
    return try {
        launch(ask)
        true
    } catch (e: ActivityNotFoundException) {
        AppLog.warn("asking for the screen lock", e)
        false
    }
}

/**
 * Does something only once the phone's screen lock is given, saying why it
 * is asked: at once on a phone with none, which guards nothing else either.
 * Given up, nothing is done.
 */
@Composable
internal fun rememberOwner(): (why: String, then: () -> Unit) -> Unit {
    val context = LocalContext.current
    var pending by remember { mutableStateOf<(() -> Unit)?>(null) }
    val asking = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        val then = pending
        pending = null
        if (it.resultCode == Activity.RESULT_OK) {
            (context.applicationContext as LicashApp).lock.opened()
            then?.invoke()
        }
    }
    return { why, then ->
        pending = then
        if (!askOwner(context, why, asking::launch)) {
            pending = null
            then()
        }
    }
}

/**
 * Over the app while its [AppLock] is closed, a screen of its own so that
 * what was being done under it, sheets included, is kept: back leaves the
 * app.
 */
class LockActivity : ComponentActivity() {
    private val lock get() = (application as LicashApp).lock

    private val asking = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        if (it.resultCode == RESULT_OK) unlocked()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        onBackPressedDispatcher.addCallback(this) { moveTaskToBack(true) }
        setContent {
            LicashTheme {
                Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
                    Column(Modifier.safeDrawingPadding().padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                        Spacer(Modifier.weight(1f))
                        Wordmark(size = 40)
                        Spacer(Modifier.weight(1f))
                        BigButton("Unlock", Modifier.fillMaxWidth().testTag("unlock"), onClick = ::ask)
                        Spacer(Modifier.height(24.dp))
                    }
                }
            }
        }
        if (savedInstanceState == null) ask()
    }

    override fun onStart() {
        super.onStart()
        // Opened over another copy of this screen, or the phone's screen lock removed since.
        if (!lock.closed()) finish()
    }

    private fun ask() {
        if (!askOwner(this, "Unlock to open Licash", asking::launch)) unlocked()
    }

    private fun unlocked() {
        lock.opened()
        finish()
    }
}
