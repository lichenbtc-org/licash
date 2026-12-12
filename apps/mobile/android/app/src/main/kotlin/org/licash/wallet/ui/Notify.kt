package org.licash.wallet.ui

import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp

/** The reason for notifications, said before the system asks for them. */
internal const val NOTIFY_TITLE = "Know when money arrives"
internal const val NOTIFY_SAYS = "Licash can tell you when a payment arrives or it finishes catching up."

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
