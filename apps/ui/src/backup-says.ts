// What a wallet with a vault must know of its backups.

/** A vault is not in the 24 words: what they bring back is the keys and the coins onchain (docs/web.md, docs/desktop.md). */
export const WORDS_NOT_VAULT = "The 24 words don't restore a contract. A backup file does: keep one.";

// ---- The page after a wallet is made (Setup.kt `BackupFirst`) ----

/** What the words bring back. */
export const BACKUP_WORDS = "Your 24 recovery words bring back your keys and bitcoin you hold onchain. Write them on paper and never share them.";

/** What they do not, and what does: with a folder to back up to, the automatic backup; else a backup file. */
export const BACKUP_AUTO = (folder: boolean, where: string): string =>
  folder
    ? `Your balance is held in hubs: the words alone do not bring it back. The automatic backup does. It saves your balance each time it changes, encrypted with your words, to a folder you choose. Pick one a sync app copies off this ${where}.`
    : "Your balance is held in hubs: the words alone do not bring it back. A backup file does: Settings, Backup makes one, encrypted with your words.";

/** That restoring takes both. */
export const BACKUP_BOTH = "Restoring needs both: the backup, and the words to open it.";

/** Whether `typed` is a wallet birthday: a block number above 0 (Backup.kt `badBirthday`). */
export const birthdayOk = (typed: string): boolean => /^[1-9]\d*$/.test(typed.trim());

/** What is said under the birthday field (Backup.kt): a block number, or what leaving it empty does here (the web looks from now, as it keeps no chain of its own). */
export const birthdayHint = (kind: "desktop" | "web", bad: boolean): string =>
  bad ? "A block number" : `The block written with the words. Empty: looks ${kind === "web" ? "from now" : "through all of Bitcoin"}.`;
