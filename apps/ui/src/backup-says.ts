// What a wallet with a vault must know of its backups.

import { msat } from "./format";
import type { HubBackupStatus, HubRestore } from "./types";

/** A vault is not in the recovery words: what they bring back is the keys and the coins onchain (docs/web.md, docs/desktop.md). */
export const WORDS_NOT_VAULT = "The recovery words don't restore a contract. A backup file does: keep one.";

// ---- The page after a wallet is made (Setup.kt `BackupFirst`) ----

/** What the page says: the words first, and why the backups under them are needed too (Setup.kt `BACKUP_FIRST`). */
export const BACKUP_FIRST = "Write down your recovery words. They bring back your keys and open the backups below, which hold your balance at hubs as last saved.";

/** The row of the folder while none is chosen: for those who sync one, never needed to go on (Setup.kt `FOLDER_FIRST`). */
export const FOLDER_FIRST = "Optional: a folder you sync elsewhere";

/** What restoring from the words alone brings back: the backups are looked for, none promised (Backup.kt `RESTORE_WORDS`). */
export const RESTORE_WORDS = "Your keys, and any sealed backup found";

/** Two facts of a backup, each said once, where it is made (Setup.kt `BACKUP_SYNC`): the folder must leave the device (`where`: phone, computer...). */
export const BACKUP_SYNC = (where: string): string => `Save a backup to a folder that syncs off your ${where} (a cloud or another device).`;

/** ...and that restoring takes it and the words (Setup.kt `BACKUP_BOTH`). */
export const BACKUP_BOTH = (folder: boolean): string =>
  `To restore you need the ${folder ? "backup" : "backup file"} and your recovery words.`;

/** What the automatic backup sheet says it does: what is saved, when, and that the words are still needed (Setup.kt `BACKUP_SAVES`). */
export const BACKUP_SAVES = "Licash saves your wallet to the folder you choose after every change, encrypted. Restoring still needs your recovery words.";

/** Said where a file holding everything is made or restored (Backup.kt `ONE_COPY`). */
export const ONE_COPY = "Use it on one device only: a wallet live on two devices can lose money.";

/** What the hub backups switch says it does (Backup.kt `HUB_BACKUPS_SAYS`). */
export const HUB_BACKUPS_SAYS = "Keeps a sealed copy of your notes at your hubs, for about 2 sats a day for each. It can be read only with your recovery words.";

/** Said on Home while a wallet's owner has yet to choose: what is not on, and what it would do (`HUB_BACKUPS_SAYS`). */
export const HUB_BACKUPS_DUE = "Hub backups are not on for this wallet.";

/** Said under the switch while it is not yet chosen. */
export const HUB_BACKUPS_UNSAVED = "Nothing is saved until it is turned on.";

/** Where the backups at one hub stand, in a line: when last saved, how the last check went, why a later write was not saved and why a contract's record was not (Backup.kt `hubBackupLine`); `at` words a moment in Unix seconds. */
export function hubBackupLine(status: HubBackupStatus, at: (seconds: number) => string): string {
  const saved = status.last_written_at !== null ? `Saved ${at(status.last_written_at)}` : status.last_reason ? `Not saved: ${status.last_reason}` : "Not saved yet";
  const check = status.audit_ok === true ? ", last check ok" : status.audit_ok === false ? `, last check failed${status.audit_reason ? `: ${status.audit_reason}` : ""}` : "";
  const since = status.last_written_at !== null && status.last_reason ? `. Not saved since: ${status.last_reason}` : "";
  const record = status.record_reason ? `. Contract record not saved: ${status.record_reason}` : "";
  return saved + check + since + record;
}

/** The hubs to ask for a backup, once each: those the wallet trusts, those recommended and those found, by address without a closing slash. */
export function candidateHubs(...lists: string[][]): string[] {
  const seen = new Set<string>();
  const urls: string[] = [];
  for (const url of lists.flat()) {
    const key = url.trim().replace(/\/+$/, "");
    if (!key || seen.has(key)) continue;
    seen.add(key);
    urls.push(key);
  }
  return urls;
}

/** What a look for the backups at the hubs found, in a line or two; `at` words a moment in Unix seconds. */
export function hubRestoreSays(found: HubRestore, at: (seconds: number) => string): string {
  const missed = found.unreachable.length
    ? ` ${found.unreachable.length === 1 ? "A hub" : `${found.unreachable.length} hubs`} of it did not answer: look again later to take the notes there.`
    : "";
  if (found.made_at === null) {
    const trouble = found.problems.length ? ` ${found.problems.length === 1 ? "A hub" : `${found.problems.length} hubs`} could not be asked.` : "";
    return `No backup of these words was found at the hubs asked.${trouble}`;
  }
  const notes = found.notes === 0 ? "No notes to add" : `${found.notes} ${found.notes === 1 ? "note" : "notes"} taken`;
  return `The backup of ${at(found.made_at)} was read: ${notes}, ${msat(found.balance_msat)} to spend at your hubs.${missed}`;
}

/** Said of contracts a look for the hub backups brought back and holds: closing one asks to confirm the backup is the only copy in use (`RESTORED_CLOSE_SAYS`). */
export const CONTRACTS_HELD_SAYS = "They are held: closing one asks you to confirm this is the only copy in use.";

/** What a look for the hub backups did with contracts, a line each: how many came back, that they are held where any came without its recovery, and each record that could not be kept. Nothing where there were none. */
export function hubRestoreContractLines(found: HubRestore): string[] {
  const lines: string[] = [];
  if (found.contracts > 0) {
    lines.push(`${found.contracts} ${found.contracts === 1 ? "contract" : "contracts"} brought back`);
    if (found.contracts > found.recoveries) lines.push(CONTRACTS_HELD_SAYS);
  }
  return lines.concat(found.contract_problems);
}

/** Whether `typed` is a wallet birthday: a block number above 0 (Backup.kt `badBirthday`). */
export const birthdayOk = (typed: string): boolean => /^[1-9]\d*$/.test(typed.trim());

/** What is said under the birthday field (Backup.kt): a block number, or what leaving it empty does here (the web looks from now, as it keeps no chain of its own). */
export const birthdayHint = (kind: "desktop" | "web", bad: boolean): string =>
  bad ? "A block number" : `The block written with the words. Empty: looks ${kind === "web" ? "from now" : "through all of Bitcoin"}.`;

/** Said under the words and the birthday shown: both are written down (Backup.kt `WRITE_DOWN`). */
export const WRITE_DOWN = "Write down the words and the birthday.";

/** What copying the words puts on the clipboard: the words, then a line `birthday BLOCK` when it is known (Backup.kt `phraseCopy`). */
export const phraseCopy = (words: string[], birthday: number | null): string => words.join(" ") + (birthday ? `\nbirthday ${birthday}` : "");

/** Words a recovery phrase is made of (Backup.kt `PHRASE_WORDS`). */
export const PHRASE_WORDS = 12;

/** Said in place of the words of a wallet with none, made before they were 12 (Backup.kt `NO_WORDS`). */
export const NO_WORDS = "This wallet is from an older version, and its 24 words no longer restore it. Send what it holds to a new wallet. Until then, only a backup file restores it.";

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
