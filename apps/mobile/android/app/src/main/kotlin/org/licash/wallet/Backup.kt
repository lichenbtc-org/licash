package org.licash.wallet

import java.time.LocalDate
import org.licash.core.Network

/** Words a recovery phrase is made of. */
const val PHRASE_WORDS = 24

/**
 * The words of a phrase as typed or pasted: lowercase, in order, numbers
 * and punctuation of a written list dropped ("1. abandon, 2. ability").
 */
fun phraseWords(text: String): List<String> =
    text.lowercase().split(Regex("[^a-z]+")).filter { it.isNotEmpty() }

/** The keyword of the line copied after the words, then the block ("birthday" is no word of BIP39's list). */
private const val BIRTHDAY_WORD = "birthday"

/** What copying the words puts on the clipboard: the words, then a line `birthday BLOCK` when it is known. */
fun phraseCopy(words: List<String>, birthday: UInt?): String =
    words.joinToString(" ") + (birthday?.let { "\n$BIRTHDAY_WORD $it" } ?: "")

/** Words pasted or typed in the restore, and the wallet birthday if a `birthday BLOCK` line came with them. */
data class PastedPhrase(val words: List<String>, val birthday: UInt?)

private val BIRTHDAY_LINE = Regex("$BIRTHDAY_WORD[\\s:=#-]*(?:block\\s*)?(\\d+(?:,\\d{3})*)?")

/**
 * Reads what [phraseCopy] makes, as [phraseWords] reads the words alone:
 * the `birthday BLOCK` part (whitespace, a colon or "block" between,
 * grouped digits) is taken out, and the rest is the words.
 */
fun parsePhrase(text: String): PastedPhrase {
    val lower = text.lowercase()
    val found = BIRTHDAY_LINE.find(lower) ?: return PastedPhrase(phraseWords(lower), null)
    val block = found.groupValues[1].replace(",", "").toUIntOrNull()
    return PastedPhrase(phraseWords(lower.removeRange(found.range)), block)
}

/** A full backup's file name, its network told apart from Bitcoin's. */
fun backupName(network: Network, on: LocalDate): String {
    val name = if (network == Network.BITCOIN) "licash" else "licash-${network.name.lowercase()}"
    return "$name-backup-$on.licash"
}
