// What a wallet with a vault must know of its backups.

/** A vault is not in the 24 words: what they bring back is the keys and the coins onchain (docs/web.md, docs/desktop.md). */
export const WORDS_NOT_VAULT = "The 24 words don't restore a contract. A backup file does: keep one.";

// ---- The page after a wallet is made (Setup.kt `BackupFirst`) ----

/** The two facts of a backup, each said once, where it is made (Setup.kt `BACKUP_SYNC`): the folder must leave the device (`where`: phone, computer...); with no folder to back up to, a backup file must. */
export const BACKUP_SYNC = (folder: boolean, where: string): string =>
  folder
    ? `Save a backup to a folder that syncs off your ${where} (a cloud or another device).`
    : `Keep your backup file off your ${where} (a cloud or another device): Settings, Backup makes one.`;

/** ...and that restoring takes it and the words (Setup.kt `BACKUP_BOTH`). */
export const BACKUP_BOTH = (folder: boolean): string =>
  `To restore you need the ${folder ? "backup" : "backup file"} and your 24 words.`;

/** What the automatic backup sheet says it does: what is saved, when, and that the words are still needed (Setup.kt `BACKUP_SAVES`). */
export const BACKUP_SAVES = "Licash saves your wallet to the folder you choose after every change, encrypted. Restoring still needs your 24 words.";

/** Said where a file holding everything is made or restored (Backup.kt `ONE_COPY`). */
export const ONE_COPY = "Use it on one phone only: a wallet live on two phones can lose money.";

/** Whether `typed` is a wallet birthday: a block number above 0 (Backup.kt `badBirthday`). */
export const birthdayOk = (typed: string): boolean => /^[1-9]\d*$/.test(typed.trim());

/** What is said under the birthday field (Backup.kt): a block number, or what leaving it empty does here (the web looks from now, as it keeps no chain of its own). */
export const birthdayHint = (kind: "desktop" | "web", bad: boolean): string =>
  bad ? "A block number" : `The block written with the words. Empty: looks ${kind === "web" ? "from now" : "through all of Bitcoin"}.`;

/** Said under the words and the birthday shown: both are written down (Backup.kt `WRITE_DOWN`). */
export const WRITE_DOWN = "Write down the words and the birthday.";

/** What copying the words puts on the clipboard: the words, then a line `birthday BLOCK` when it is known (Backup.kt `phraseCopy`). */
export const phraseCopy = (words: string[], birthday: number | null): string => words.join(" ") + (birthday ? `\nbirthday ${birthday}` : "");

const BIRTHDAY_LINE = /birthday[\s:=#-]*(?:block\s*)?(\d+(?:,\d{3})*)?/;

/**
 * Words pasted or typed in a restore, split from the `birthday BLOCK` line that
 * copying them adds (Backup.kt `parsePhrase`): `words` is the text without it
 * (lowercase, trimmed, untouched where there is none), `birthday` its block as
 * digits, if it came with one that fits a block number.
 */
export function parsePhrase(text: string): { words: string; birthday: string | null } {
  const lower = text.toLowerCase();
  const found = BIRTHDAY_LINE.exec(lower);
  if (!found) return { words: lower.trim(), birthday: null };
  const block = (found[1] ?? "").replace(/,/g, "");
  const fits = block !== "" && Number(block) <= 0xffffffff && birthdayOk(block);
  return { words: (lower.slice(0, found.index) + " " + lower.slice(found.index + found[0].length)).trim(), birthday: fits ? block : null };
}
