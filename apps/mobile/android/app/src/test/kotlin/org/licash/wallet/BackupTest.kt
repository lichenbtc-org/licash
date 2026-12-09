package org.licash.wallet

import java.time.LocalDate
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.licash.core.Network
import org.licash.wallet.ui.autoBackupState

class BackupTest {
    @Test fun aWrittenListOfWordsReadsAsTheWordsAlone() {
        assertEquals(listOf("abandon", "ability", "zoo"), phraseWords(" 1. Abandon,\n2) ability\t 24. ZOO "))
        assertEquals(emptyList<String>(), phraseWords("  1. 2. "))
    }

    @Test fun theCopiedWordsCarryTheBirthdayOnALineAfterThem() {
        assertEquals("abandon ability zoo\nbirthday 800000", phraseCopy(listOf("abandon", "ability", "zoo"), 800_000u))
        assertEquals("abandon ability zoo", phraseCopy(listOf("abandon", "ability", "zoo"), null))
    }

    @Test fun theCopiedLineReadsBackAsWordsAndABirthday() {
        val words = listOf("abandon", "ability", "zoo")
        assertEquals(PastedPhrase(words, 800_000u), parsePhrase(phraseCopy(words, 800_000u)))
        assertEquals(PastedPhrase(words, null), parsePhrase(phraseCopy(words, null)))
        // Numbered, wrapped, any case, the line moved or spelled out: the same.
        assertEquals(PastedPhrase(words, 7u), parsePhrase(" 1. Abandon,\n2) ability\t 24. ZOO \n\n Birthday:  block 7 "))
        assertEquals(PastedPhrase(words, 800_000u), parsePhrase("birthday 800,000\nabandon ability zoo"))
    }

    @Test fun aBirthdayLineIsNeverAWordOfThePhrase() {
        val none = parsePhrase("abandon birthday")
        assertEquals(PastedPhrase(listOf("abandon"), null), none)
        assertEquals(PastedPhrase(listOf("abandon"), null), parsePhrase("abandon birthday 99999999999"))
    }

    @Test fun aBackupFileTellsItsNetworkApartFromBitcoins() {
        val day = LocalDate.of(2026, 11, 16)
        assertEquals("licash-backup-2026-11-16.licash", backupName(Network.BITCOIN, day))
        assertEquals("licash-signet-backup-2026-11-16.licash", backupName(Network.SIGNET, day))
    }

    @Test fun automaticBackupsTellWhetherOnAndWhatFails() {
        assertEquals("Off: everything, to a folder you sync", autoBackupState(null))
        assertEquals("On, none written yet", autoBackupState(AutoBackup(at = null)))
        assertEquals("Failing: the folder is gone.", autoBackupState(AutoBackup(at = 1L, problem = "the folder is gone.")))
        assertTrue(autoBackupState(AutoBackup(at = 1_800_000_000_000L)).startsWith("On, last "))
    }
}
