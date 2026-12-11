// The notes a line of the history spent and made, drawn (Flow.kt): each a bar
// as long as its amount's bits (a note twice as large, a step longer), those
// spent on the left, those made on the right by whom they went to. The
// numbers and the words are here; the drawing is notes-flow.tsx.

import { msat } from "./format";
import type { Activity, NotesOf } from "./types";

export type PaidTo = NotesOf["paid"][number]["to"];

/** Notes made for one part of a payment, in msat: `to` whom, or the wallet's (`null`, as received). */
export interface Bucket {
  to: PaidTo | null;
  amount: number;
  notes: number[];
}

/** The notes spent, and those made, by whom they went to: in msat. */
export interface Flow {
  spent: number[];
  out: Bucket[];
}

/** The bits of `amount`: 1 for 1 msat, 10 for 1 sat (1,000 msat), 13 for 4,096 msat. */
export const bits = (amount: number): number => (amount < 1 ? 0 : Math.floor(Math.log2(amount)) + 1);

const ORDER: PaidTo[] = ["payee", "itself", "hub", "kept"];

/** What `notes` spent and made, drawn: the parts paid, payee first; or, none paid (as received), the notes made the wallet's. The hub's fee is one bar, not notes. Nothing to draw, null. */
export function flowOf(notes: NotesOf): Flow | null {
  const spent = notes.spent.map((n) => n.amount_msat);
  // The note paid to the wallet itself is among those it made: drawn once, as that part, not again as kept.
  const kept = notes.made.map((n) => n.amount_msat);
  const own = notes.paid.find((p) => p.to === "itself");
  const at = own ? kept.indexOf(own.amount_msat) : -1;
  if (at >= 0) kept.splice(at, 1);
  const paid = notes.paid
    .filter((p) => p.amount_msat > 0)
    .sort((a, b) => ORDER.indexOf(a.to) - ORDER.indexOf(b.to))
    // A part paid is one note, the wallet's own change are those it made, the hub's fee none.
    .map((p): Bucket => ({ to: p.to, amount: p.amount_msat, notes: p.to === "kept" ? kept : p.to === "hub" ? [] : [p.amount_msat] }));
  const out = paid.length ? paid : notes.made.length ? [{ to: null, amount: notes.made.reduce((s, n) => s + n.amount_msat, 0), notes: notes.made.map((n) => n.amount_msat) }] : [];
  return spent.length === 0 && out.length === 0 ? null : { spent, out };
}

const notesWord = (count: number): string => (count === 1 ? "1 note" : `${count} notes`);

/** How many notes `flow` spent and made, not to count its bars: `41 notes in, 22 out (3 kept).` (kept: the wallet's change; the hub's fee is no notes), or, none spent, `2 notes made.` (Flow.kt `inAndOut`). */
export function inAndOut(flow: Flow): string {
  const out = flow.out.reduce((s, b) => s + b.notes.length, 0);
  if (flow.spent.length === 0) return `${notesWord(out)} made.`;
  const kept = flow.out.filter((b) => b.to === "kept").reduce((s, b) => s + b.notes.length, 0);
  return `${notesWord(flow.spent.length)} in, ${out} out${kept > 0 ? ` (${kept} kept).` : "."}`;
}

/** Where notes of none spent came from, in words. */
export function from(kind: Activity["kind"]): string {
  switch (kind) {
    case "moved":
    case "funded":
    case "onchain":
      return "From onchain";
    case "invoice":
      return "Over Lightning";
    case "swap":
      return "From the provider";
    default:
      return "From the payer";
  }
}

/** Whom a part went to, in a word: a heading of the drawing. */
export function shortTo(kind: Activity["kind"], to: PaidTo | null): string {
  switch (to) {
    case "payee":
      return kind === "lightning" ? "Invoice" : kind === "payout" || kind === "swap" ? "Provider" : "Payee";
    case "itself":
      return "This wallet";
    case "hub":
      return "Hub fee";
    case "kept":
      return "Kept";
    default:
      return "Yours";
  }
}

/** The drawing's heading over what was spent. */
export const spentHeading = (flow: Flow, kind: Activity["kind"]): string => (flow.spent.length === 0 ? from(kind) : `Spent · ${msat(flow.spent.reduce((s, n) => s + n, 0))}`);

// The drawing's measures, in the units of its own box (Flow.kt: dp).
export const ROW = 22;
export const BAR = 14;
export const HEAD = 22;
export const LABEL = 46;
export const WIDTH = 360;

/** A bar's length for `amount`, the longest of `flow` filling `longest` (at least one bit). */
export const barLength = (amount: number, most: number, longest: number): number => (longest * Math.max(bits(amount), 1)) / Math.max(most, 1);

/** The height the drawing needs, and the bar rows on each side. */
export function sizeOf(flow: Flow): { height: number; left: number; right: number; most: number } {
  const shown = flow.out.map((b) => (b.notes.length ? b.notes : [b.amount]));
  const most = Math.max(1, ...flow.spent.map(bits), ...shown.flat().map(bits));
  const left = Math.max(flow.spent.length, 1);
  const right = shown.reduce((s, n) => s + n.length, 0);
  return { height: Math.max(HEAD + ROW * left, HEAD * shown.length + ROW * right), left, right, most };
}

/** `text` cut with an ellipsis to fit `width` units at about `em` units a character. */
export function fit(text: string, width: number, em = 5.6): string {
  const room = Math.floor(width / em);
  if (room <= 0) return "";
  return text.length <= room ? text : `${text.slice(0, Math.max(room - 1, 0))}…`;
}
