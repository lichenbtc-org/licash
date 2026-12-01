package org.licash.wallet.ui

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Test
import org.licash.wallet.digits

class AmountTest {
    @Test
    fun only_digits_are_typed_no_leading_zeros_at_most_sixteen() {
        assertEquals("5000", amountDigits("5,000 sat"))
        assertEquals("12", amountDigits("0012"))
        assertEquals("", amountDigits("000"))
        assertEquals("", amountDigits("-.,"))
        assertEquals("1234567890123456", amountDigits("12345678901234567"))
    }

    @Test
    fun thousands_are_set_apart_as_amounts_show_elsewhere() {
        for (n in listOf(1L, 12L, 123L, 1_234L, 12_345L, 123_456L, 1_234_567L, 2_100_000_000_000_000L)) {
            assertEquals(digits(n.toULong()), grouped(n.toString()).text)
        }
        assertEquals("", grouped("").text)
    }

    @Test
    fun each_offset_lands_by_its_digit_past_the_commas() {
        // "1,234": before 1, before 2 (past the comma), before 3, before 4, past 4.
        assertArrayEquals(intArrayOf(0, 2, 3, 4, 5), grouped("1234").at)
        assertArrayEquals(intArrayOf(0, 1, 2, 3), grouped("123").at)
        assertArrayEquals(intArrayOf(0, 1, 3, 4, 5, 7, 8, 9, 10), grouped("12345678").at)
        assertArrayEquals(intArrayOf(0), grouped("").at)
    }

    @Test
    fun an_amount_takes_up_to_three_decimals_of_a_sat() {
        assertEquals("12345.5", amountText("12345.5"))
        assertEquals("0.25", amountText(".25"))
        assertEquals("7.5", amountText("007.5"))
        assertEquals("1.123", amountText("1.12345"))
        assertEquals("1.", amountText("1."))
        assertEquals("12", amountText("12"))
        assertEquals("", amountText(""))
        // A second point, or anything else, is not typed.
        assertEquals("1.23", amountText("1.2.3"))
        assertEquals("5", amountText("5 sat"))
    }

    @Test
    fun a_comma_typed_after_the_amount_is_its_point_and_pasted_ones_its_thousands() {
        assertEquals("12.", amountText("12,", was = "12"))
        // The field then holds the point, and goes on from it.
        assertEquals("12.5", amountText("12.5", was = "12."))
        assertEquals("12345", amountText("12,345", was = ""))
        assertEquals("12345.5", amountText("12,345.5", was = "1"))
    }

    @Test
    fun a_typed_amount_is_in_msat_and_shown_back_as_typed() {
        assertEquals(12_345_500L, typedMsat("12345.5"))
        assertEquals(1L, typedMsat("0.001"))
        assertEquals(null, typedMsat("0"))
        assertEquals(null, typedMsat(""))
        assertEquals(null, typedMsat("0."))
        assertEquals("12345.5", msatText(12_345_500L))
        assertEquals("0.001", msatText(1L))
        assertEquals("21", msatText(21_000L))
    }

    @Test
    fun only_the_whole_sat_of_an_amount_are_set_apart() {
        val g = groupedAmount("12345.5")
        assertEquals("12,345.5", g.text)
        // Past the comma for the whole sat, one on for the point and its decimals.
        assertArrayEquals(intArrayOf(0, 1, 3, 4, 5, 6, 7, 8), g.at)
        assertEquals("1,234", groupedAmount("1234").text)
        assertEquals("0.5", groupedAmount("0.5").text)
    }
}
