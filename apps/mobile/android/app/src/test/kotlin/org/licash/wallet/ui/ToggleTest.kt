package org.licash.wallet.ui

import androidx.compose.material3.ColorScheme
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import org.junit.Assert.assertTrue
import org.junit.Test

class ToggleTest {
    /** WCAG's contrast ratio of `a` and `b`. */
    private fun contrast(a: Color, b: Color): Float {
        val (high, low) = listOf(a.luminance(), b.luminance()).sortedDescending()
        return (high + 0.05f) / (low + 0.05f)
    }

    /**
     * An off switch is seen as one to turn: its thumb stands out of its
     * track (Material's `surfaceContainerHighest`) by 3:1 at least, as
     * WCAG asks of controls, and of the screen behind it, in both themes.
     */
    @Test
    fun an_off_switch_stands_out_as_one_to_turn_in_both_themes() {
        for ((theme, scheme) in listOf<Pair<String, ColorScheme>>("dark" to DarkColors, "light" to LightColors)) {
            val thumb = switchOffColor(scheme)
            val track = contrast(thumb, scheme.surfaceContainerHighest)
            val screen = contrast(thumb, scheme.background)
            assertTrue("$theme: thumb on its track $track:1", track >= 3f)
            assertTrue("$theme: thumb on the screen $screen:1", screen >= 3f)
            // Not drawn as a hairline, as before.
            val hairline = contrast(scheme.outline, scheme.surfaceContainerHighest)
            assertTrue("$theme: no brighter than a hairline", track > hairline)
        }
    }
}
