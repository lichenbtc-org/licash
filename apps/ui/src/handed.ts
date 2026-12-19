// A file handed to the app, opened with it (Handover.kt `handed`): what it
// holds decides what is done, not its name or type, which another app may
// have made anything of. A payment opens Send as if pasted; a wallet's backup
// is never restored by opening it; anything else is not ours. Where it comes
// from: the browser's file handler (`launchQueue`, web-entry.ts) and the
// desktop app's file associations (`take_file`, link-watch.tsx).

import { arrived, noticed } from "./payment-link";
import { NOT_LICASH } from "./receive-logic";

/** The most of a file read: a payment is some kilobytes (Handover.kt `MOST_READ`). */
export const MOST_READ = 1 << 20;

/** What opening a wallet's backup says (Handover.kt `BACKUP_OPENED`). */
export const BACKUP_OPENED = "That's a wallet backup: it is never restored by opening it. To restore it, choose Restore a wallet when setting up the app.";

/** Said of a payment handed over that the wallet holds already: nothing went wrong (Handover.kt `ALREADY_RECEIVED`). */
export const ALREADY_RECEIVED = "This payment is in your wallet already, as delivered before. Nothing more to do.";

/** Whether a failure of taking a payment says the wallet holds it already: the wallet's own words for it (Handover.kt `alreadyReceived`). */
export const alreadyReceived = (failure: { message?: unknown }): boolean => typeof failure.message === "string" && failure.message.includes("received already");

export type Handed = { type: "payment"; json: string } | { type: "backup" } | { type: "other" };

/** What `head` holds, the start of a file of at most `MOST_READ` bytes (`more`: it has more, which is more than a payment). */
export function handed(head: Uint8Array, more = false): Handed {
  // A tar archive is a backup (the app's `.licash` backups are one).
  if (head.length > 262 && new TextDecoder("ascii").decode(head.subarray(257, 262)) === "ustar") return { type: "backup" };
  if (more) return { type: "other" };
  const text = new TextDecoder().decode(head).trim();
  const parts = ['"hub"', '"signed"', '"notes"', '"unlock"'];
  return text.startsWith("{") && parts.every((p) => text.includes(p)) ? { type: "payment", json: text } : { type: "other" };
}

/** A file's start, at most `MOST_READ` bytes and one more to tell it has more. */
export async function headOf(file: Pick<Blob, "slice">): Promise<{ head: Uint8Array; more: boolean }> {
  const bytes = new Uint8Array(await file.slice(0, MOST_READ + 1).arrayBuffer());
  return { head: bytes.subarray(0, MOST_READ), more: bytes.length > MOST_READ };
}

/** A payment file's text, trimmed, or null if it has more than `MOST_READ` bytes, which is more than a payment. */
export async function paymentText(file: Pick<Blob, "slice">): Promise<string | null> {
  const { head, more } = await headOf(file);
  return more ? null : new TextDecoder().decode(head).trim();
}

/** A file's bytes arrived: a payment waits to open Send, anything else is said once the wallet is open. */
export function fileArrived(head: Uint8Array, more = false): void {
  const held = handed(head, more);
  if (held.type === "payment") arrived(held.json);
  else noticed(held.type === "backup" ? BACKUP_OPENED : NOT_LICASH, held.type === "other");
}
