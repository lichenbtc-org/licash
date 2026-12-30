package org.licash.wallet.ui

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat

/** The reason for notifications, said before the system asks for them. */
internal const val NOTIFY_TITLE = "Know when money arrives"
internal const val NOTIFY_SAYS = "Licash can tell you when a payment arrives, and warn you when a contract needs you before its deadline."

/** Why notifications are asked for: `allow` goes on to the system's question, `later` leaves it. */
@Composable
internal fun NotifyWhy(allow: () -> Unit, later: () -> Unit) {
    Sheet(NOTIFY_TITLE, later) {
        Say(NOTIFY_SAYS)
        BigButton("Allow notifications", Modifier.fillMaxWidth().testTag("notify-allow"), onClick = allow)
        Spacer(Modifier.height(8.dp))
        BigButton("Not now", Modifier.fillMaxWidth().testTag("notify-later"), quiet = true, onClick = later)
        Spacer(Modifier.height(24.dp))
    }
}

/** Whether notifications can be shown: before Android 13 they always can, from it only once `granted`. */
internal fun notifies(sdk: Int, granted: Boolean): Boolean = sdk < 33 || granted

/** Whether this app's notifications show now: what a screen may promise of them. */
@Composable
internal fun notificationsOn(): Boolean {
    val context = LocalContext.current
    return notifies(
        Build.VERSION.SDK_INT,
        ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED,
    )
}

/** What the first catching up says of leaving the app: its progress in a notification only if `notifying`. */
internal fun leaveSays(notifying: Boolean): String =
    if (notifying) "You can leave the app: it keeps catching up, its progress in a notification." else "You can leave the app: it keeps catching up."
