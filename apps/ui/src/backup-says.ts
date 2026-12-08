// What a wallet with a vault must know of its backups.

/** A vault is not in the 24 words: what they bring back is the keys and the coins onchain (docs/web.md, docs/desktop.md). */
export const WORDS_NOT_VAULT = "The 24 words don't restore a contract. A backup file does: keep one.";

// ---- The page after a wallet is made (Setup.kt `BackupFirst`) ----

/** The two facts of a backup, each said once, where it is made (Setup.kt `BACKUP_SYNC`): the folder must leave the device (`where`: phone, computer...); with no folder to back up to, a backup file must. */
export const BACKUP_SYNC = (folder: boolean, where: string): string =>
  folder
    ? `Keep this folder synced off your ${where} (a cloud or another device).`
    : `Keep your backup file off your ${where} (a cloud or another device): Settings, Backup makes one.`;

/** ...and that restoring takes it and the words (Setup.kt `BACKUP_BOTH`). */
export const BACKUP_BOTH = (folder: boolean): string =>
  `To restore you need this ${folder ? "folder" : "file"} and your 24 words.`;

/** Whether `typed` is a wallet birthday: a block number above 0 (Backup.kt `badBirthday`). */
export const birthdayOk = (typed: string): boolean => /^[1-9]\d*$/.test(typed.trim());

/** What is said under the birthday field (Backup.kt): a block number, or what leaving it empty does here (the web looks from now, as it keeps no chain of its own). */
export const birthdayHint = (kind: "desktop" | "web", bad: boolean): string =>
  bad ? "A block number" : `The block written with the words. Empty: looks ${kind === "web" ? "from now" : "through all of Bitcoin"}.`;
