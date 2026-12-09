package org.licash.wallet.ui

import org.junit.Assert.assertEquals
import org.junit.Test
import org.licash.core.Activity
import org.licash.core.Contact
import org.licash.core.Kind
import org.licash.core.State
import org.licash.wallet.key

class ContactsTest {
    private fun contact(name: String) = Contact(name = name, code = "licash1$name")

    private fun sent(id: String) =
        Activity(id = id, kind = Kind.SENT, state = State.DONE, amountMsat = 1_000uL, feeMsat = 0uL, detail = "", at = null)

    private val all = listOf("Ann", "Bob", "Cy", "Dee", "Eve").map(::contact)

    @Test
    fun the_contacts_paid_last_come_first_then_the_rest_in_order() {
        // The history is newest first: Dee paid last, then Bob, Dee again.
        val lines = listOf(sent("1"), sent("2"), sent("3"))
        val names = mapOf(lines[0].key to "Dee", lines[1].key to "Bob", lines[2].key to "Dee")
        assertEquals(listOf("Dee", "Bob", "Ann"), recentContacts(all, lines, names).map { it.name })
    }

    @Test
    fun a_wallet_never_paid_shows_the_first_three_in_the_order_it_gives() {
        assertEquals(listOf("Ann", "Bob", "Cy"), recentContacts(all, emptyList(), emptyMap()).map { it.name })
    }

    @Test
    fun a_name_of_a_line_forgotten_since_shows_no_one() {
        val lines = listOf(sent("1"))
        assertEquals(listOf("Ann", "Bob"), recentContacts(all.take(2), lines, mapOf(lines[0].key to "Zed")).map { it.name })
    }

    @Test
    fun the_search_matches_part_of_a_name_whatever_its_case() {
        assertEquals(listOf("Dee", "Eve"), matching(all, " E").map { it.name })
        assertEquals(all, matching(all, ""))
        assertEquals(emptyList<Contact>(), matching(all, "zz"))
    }
}
