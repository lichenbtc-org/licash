// Receipt lines among the lines of Activity: a receipt line and the activity
// of the same payment share one id and are one row; a receipt line with no
// activity yet (an offer waiting to be accepted, a lock not yet paid) is a row
// of its own. What waits on a receipt comes first.

import { toBase64 } from "./bytes";
import { canAccept, stateWords, type IssuedInvoice, type ReceiptLine } from "./receipts-logic";
import type { Activity, Stage } from "./types";

export interface MergedRow {
  key: string;
  activity: Activity;
  /** The receipt line of this payment, if it has one. */
  line: ReceiptLine | null;
  /** The row is the receipt line's own: no activity has its id. */
  own: boolean;
}

const STAGE: Record<string, Stage> = { paid: "done", pending: "pending", refunding: "pending", unknown: "pending" };

/** A receipt line as a line of the history, for the row it is shown in when no activity has the same id. */
export function lineActivity(l: ReceiptLine): Activity {
  return {
    id: l.id,
    kind: l.incoming ? "received" : "sent",
    state: STAGE[l.state] ?? "failed",
    amount_msat: l.amount_msat,
    fee_msat: l.fee_msat,
    detail: l.state,
    at: l.at,
    memo: l.description || null,
    from: null,
    code: null,
  };
}

/** Whether a row waits on a receipt: a payment to accept, or one the recipient has yet to. */
export const waiting = (r: MergedRow) => r.line !== null && (canAccept(r.line) || r.line.state === "pending");

/**
 * `history` with the receipt `lines` merged in by id. Without lines it is
 * `history` as it came. A line with no activity is put where its time puts
 * it among the activity (after those newer than it), or last with no time;
 * rows waiting on a receipt move to the front, those to accept first.
 */
export function mergeReceipts(history: Activity[], lines: ReceiptLine[]): MergedRow[] {
  if (!lines.length) return history.map((activity) => ({ key: `${activity.kind}:${activity.id}`, activity, line: null, own: false }));
  const byId = new Map(lines.map((l) => [l.id, l]));
  const rows: MergedRow[] = history.map((activity) => ({ key: `${activity.kind}:${activity.id}`, activity, line: byId.get(activity.id) ?? null, own: false }));
  const held = new Set(history.map((a) => a.id));
  for (const l of lines.filter((l) => !held.has(l.id))) {
    const activity = lineActivity(l);
    const row: MergedRow = { key: `receipt:${l.id}`, activity, line: l, own: true };
    const at = l.at;
    const before = at === null ? -1 : rows.findIndex((r) => r.activity.at !== null && r.activity.at < at);
    if (before === -1) rows.push(row);
    else rows.splice(before, 0, row);
  }
  const rank = (r: MergedRow) => (r.line && canAccept(r.line) ? 0 : waiting(r) ? 1 : 2);
  return rows.map((r, i) => ({ r, i })).sort((a, b) => rank(a.r) - rank(b.r) || a.i - b.i).map(({ r }) => r);
}

/** The lines with a signed receipt, as the file Export receipts saves; null where there is none. */
export function exportReceipts(lines: ReceiptLine[]): { name: string; base64: string; count: number } | null {
  const signed = lines.filter((l) => l.receipt);
  if (!signed.length) return null;
  const receipts = signed.map((l) => ({ id: l.id, amount_msat: l.amount_msat, description: l.description, incoming: l.incoming, at: l.at, receipt: l.receipt }));
  return { name: "licash-receipts.json", base64: toBase64(new TextEncoder().encode(JSON.stringify({ receipts }, null, 2))), count: signed.length };
}

/** The line a receipt adds under a row, short: what is to be done, or where the payment stands. `refund` is when a payment not accepted comes back, as words ("in 23 h"). */
export function receiptNote(l: ReceiptLine, refund: string): string {
  if (l.state === "pending") return l.incoming ? "Accept" : "Awaiting acceptance";
  if (l.state === "paid") return l.receipt ? "Receipt" : "Paid";
  if (l.state === "unknown") return l.stale ? "Checking…" : "Waiting";
  if (l.state === "duplicate") return l.incoming || refund === "Expired" ? "Not accepted" : `Not accepted · refund ${refund}`;
  return stateWords(l.state, l.incoming);
}

/** The invoices to list in Activity: the open ones, and the expired too unless `pendingOnly`. A paid one is its payment's row, not one of its own. */
export const invoicesShown = (invoices: IssuedInvoice[], pendingOnly: boolean): IssuedInvoice[] =>
  invoices.filter((i) => i.state === "open" || (i.state === "expired" && !pendingOnly));

/** What a row is called: what it is for, else what it is where it has no activity yet. */
export const receiptTitle = (l: ReceiptLine): string => l.description || (l.incoming ? "Payment offer" : "Signed payment");
