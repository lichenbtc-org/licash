package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Test

class FractionTest {
    @Test
    fun only_the_decimals_of_an_amount_are_set_apart() {
        val said = withFraction("12,345.5 sat")
        assertEquals("12,345.5 sat", said.text)
        assertEquals(1, said.spanStyles.size)
        assertEquals(".5", said.text.substring(said.spanStyles[0].start, said.spanStyles[0].end))
        assertEquals(".250", withFraction("0.250").let { it.text.substring(it.spanStyles[0].start, it.spanStyles[0].end) })
        assertEquals("+0.001", withFraction("+0.001").text)
    }

    @Test
    fun whole_amounts_and_anything_else_stay_plain() {
        for (text in listOf("12,345 sat", "None", "0.24%", "1 sat + 0.01%", "Up to 1.5 sat", "1.5 sat · 0.24%")) {
            assertEquals(text, withFraction(text).text)
            assertEquals(0, withFraction(text).spanStyles.size)
        }
    }
}
