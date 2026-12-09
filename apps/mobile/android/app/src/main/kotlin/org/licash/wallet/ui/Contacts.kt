package org.licash.wallet.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import org.licash.core.Activity
import org.licash.core.Contact
import org.licash.wallet.Engine
import org.licash.wallet.Ui
import org.licash.wallet.explain
import org.licash.wallet.key

/*
 * Contacts: the people the wallet pays, by name, each a payment code
 * kept. Picked to pay instead of scanning; kept after paying a code.
 */

/** How many contacts show before the rest are behind "All contacts". */
private const val INLINE_CONTACTS = 3

/**
 * The `limit` contacts to show first: those paid most recently, as the
 * history says (it names no one else: `names` are its lines' contacts, by
 * line), then the rest in the order the wallet gives them.
 */
internal fun recentContacts(contacts: List<Contact>, history: List<Activity>, names: Map<String, String>, limit: Int = INLINE_CONTACTS): List<Contact> {
    val byName = contacts.associateBy { it.name }
    val recent = history.filter { paid(it) }.mapNotNull { names[it.key] }.distinct().mapNotNull { byName[it] }
    return (recent + contacts).distinct().take(limit)
}

/** The contacts of `all` whose name has `query` in it, whatever its case: all of them while it is blank. */
internal fun matching(all: List<Contact>, query: String): List<Contact> =
    all.filter { it.name.contains(query.trim(), ignoreCase = true) }

/**
 * The contacts to pay, by name: the last paid first, the rest behind "All
 * contacts", which searches them; a tap pays one; each may be forgotten.
 * Nothing while there are none.
 */
@Composable
internal fun Contacts(engine: Engine, ui: Ui, pay: (Contact) -> Unit) {
    val scope = rememberCoroutineScope()
    var contacts by remember { mutableStateOf<List<Contact>>(emptyList()) }
    var forgetting by remember { mutableStateOf<Contact?>(null) }
    var picking by remember { mutableStateOf(false) }
    var query by remember { mutableStateOf("") }
    LaunchedEffect(Unit) { engine.contacts().onSuccess { contacts = it } }
    if (contacts.isEmpty()) return
    val recent = recentContacts(contacts, ui.history, ui.contacts)
    Text(
        "Contacts",
        modifier = Modifier.padding(top = 24.dp, bottom = 4.dp),
        style = MaterialTheme.typography.labelLarge,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
    for (c in recent) ContactRow(c, { pay(c) }) { forgetting = c }
    if (contacts.size > recent.size) Entry("All contacts", tag = "all-contacts", onClick = { picking = true })
    if (picking) {
        Sheet("Contacts", { picking = false; query = "" }) {
            OutlinedTextField(
                value = query,
                onValueChange = { query = it },
                modifier = Modifier.fillMaxWidth().testTag("contact-search"),
                singleLine = true,
                label = { Text("Search") },
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                shape = RoundedCornerShape(14.dp),
            )
            Spacer(Modifier.height(8.dp))
            val found = matching(contacts, query)
            if (found.isEmpty()) Say("No one by that name")
            for (c in found) ContactRow(c, { picking = false; query = ""; pay(c) }) { picking = false; forgetting = c }
        }
    }
    forgetting?.let { c ->
        Sheet("Forget ${c.name}?", { forgetting = null }) {
            Say("Their address is forgotten: to pay them again, scan it again.")
            BigButton("Forget", Modifier.fillMaxWidth().testTag("forget-contact"), danger = true) {
                forgetting = null
                scope.launch {
                    engine.removeContact(c.name)
                    engine.contacts().onSuccess { contacts = it }
                }
            }
        }
    }
}

/** A contact to pay with a tap, or to forget. */
@Composable
private fun ContactRow(c: Contact, pay: () -> Unit, forget: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable(onClick = pay).padding(start = 4.dp).testTag("contact ${c.name}"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(c.name, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
        IconButton(onClick = forget) {
            Icon(Icons.Filled.Close, contentDescription = "Forget ${c.name}")
        }
    }
}

/**
 * After paying the code `code`, or being paid by its wallet if `payer`:
 * whom, if a contact, else keeping it as one, by a name. `onSaved` is called
 * once it is kept, for a screen with nothing more to show to leave.
 */
@Composable
internal fun SaveContact(engine: Engine, code: String, payer: Boolean = false, onSaved: (() -> Unit)? = null) {
    val scope = rememberCoroutineScope()
    var looked by remember { mutableStateOf(false) }
    var known by remember { mutableStateOf<Contact?>(null) }
    var naming by remember { mutableStateOf(false) }
    var name by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(code) {
        known = engine.contactOf(code).getOrNull()
        looked = true
    }
    if (!looked) return
    Column(Modifier.fillMaxWidth().padding(top = 12.dp)) {
        val contact = known
        when {
            contact != null -> Text(
                if (payer) "From ${contact.name}" else "To ${contact.name}",
                modifier = Modifier.fillMaxWidth().testTag("contact"),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            naming -> {
                OutlinedTextField(
                    value = name,
                    onValueChange = { name = it },
                    modifier = Modifier.fillMaxWidth().testTag("contact-name"),
                    singleLine = true,
                    label = { Text("Their name") },
                    keyboardOptions = KeyboardOptions(
                        capitalization = KeyboardCapitalization.Words,
                        imeAction = ImeAction.Done,
                    ),
                    shape = RoundedCornerShape(14.dp),
                )
                error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                Spacer(Modifier.height(12.dp))
                BigButton("Save", Modifier.fillMaxWidth().testTag("save-contact-name"), enabled = name.isNotBlank()) {
                    scope.launch {
                        engine.saveContact(name, code).fold(
                            { known = it; naming = false; onSaved?.invoke() },
                            { error = explain(it) },
                        )
                    }
                }
            }
            else -> BigButton("Save as a contact", Modifier.fillMaxWidth().testTag("save-contact"), quiet = true) {
                naming = true
            }
        }
    }
}
