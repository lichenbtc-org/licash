// What bearer notes decide without a screen: the words of where one stands,
// the order of the list, which frame of an animated code is shown, and what
// the scanner does with what `bearer_scan` made of a frame.

import { failureOf } from "./core";
import { ago, host, msat, share } from "./format";
import type { Activity, BearerDropCode, BearerItem, BearerQuote, BearerScanned, BearerState, Failure, ScanRead, Scanned } from "./types";

/** Said before a bearer note is made, and again where it is shown. Plain: it is money in the open. */
export const BEARER_WARNING = "Whoever has this note can take the money. Until someone does, you can take it back. It never expires.";

/** Said to a taker whose note someone took first (the host's `bearer_claimed`). */
export const BEARER_CLAIMED = "Someone already took this bearer note";

/** Said by the scanner while the frames of an animated code are read. */
export const readingWords = (percent: number): string => `Reading animated code, ${Math.round(percent)}%`;

/** Where a note stands, in words. */
export function stateWords(item: Pick<BearerItem, "state" | "reason">): string {
  const words: Record<BearerState, string> = {
    making: "Making",
    waiting: "Waiting",
    taking: "Taking",
    taken_back: "Taken back",
    received: "Received",
    claimed: "Claimed by someone",
    failed: "Failed",
  };
  const said = words[item.state];
  return item.state === "failed" && item.reason ? `${said}: ${item.reason}` : said;
}

/** A note not waiting any more, where it stands and how long ago it was made (Bearer.kt `bearerRow`). */
export const goneWords = (item: Pick<BearerItem, "state" | "reason" | "created_at">, now = Date.now() / 1000): string => `${stateWords(item)} · ${ago(item.created_at, now)}`;

/** A fee exactly, as Details says it (`2.173 sat · 9.1%`), so that the preview, the result and the history agree. */
function exactFee(fee: number, of: number): string {
  const part = share(fee, of);
  return fee <= 0 ? "None" : part ? `${msat(fee)} · ${part}` : msat(fee);
}

/** Said under a note nobody could take: the fee to take it is all of it. */
export const NOT_TAKEABLE = "No one could take this note: the fee to take it is as much as it holds.";

/** What the make step says of a quoted note: the receiver's cost as the take screen words it, and whether anyone could take it. */
export function makePlan(quote: Pick<BearerQuote, "fee_msat" | "take_fee_msat">, amount: number): { takeFee: string; warning: string | null } {
  return { takeFee: exactFee(quote.take_fee_msat, amount), warning: quote.take_fee_msat >= amount ? NOT_TAKEABLE : null };
}

/** What the screen that offers to take a note says and does, by what `bearer_scan` read (fee_msat: exactly what taking it charges). */
export interface TakePlan {
  /** The fee line's value, `2 sat · 9.1%`; none while the fee is not known. */
  fee: string | null;
  /** The one action, with its cost on it. */
  button: string;
  /** What is said under the fee, if anything: the fee unknown, or the note not worth taking. */
  hint: string | null;
  /** Whether taking it can be tried: not when the fee is all of the note, which the core refuses. */
  canTake: boolean;
}

export const NOT_WORTH_TAKING = "Not worth taking: the fee is as much as the note";
export const FEE_KNOWN_AFTER_TRUST = "The fee is known once the hub is added";

/** The face value stays the headline; the cost is a fee line and on the button. `own`: this wallet's note, taken back. */
export function takePlan(note: Pick<BearerScanned, "amount_msat" | "fee_msat" | "trusted">, own = false): TakePlan {
  const base = own ? "Take back" : note.trusted ? "Take" : "Trust this hub and take it";
  const fee = note.fee_msat;
  if (fee === null) return { fee: null, button: base, hint: note.trusted ? null : FEE_KNOWN_AFTER_TRUST, canTake: true };
  const worth = fee < note.amount_msat;
  return {
    fee: exactFee(fee, note.amount_msat),
    button: fee > 0 ? `${base}, ${msat(fee)} fee` : base,
    hint: worth ? null : NOT_WORTH_TAKING,
    canTake: worth,
  };
}

/** What taking a note cost, said beside its amount in the result; none if it cost nothing. */
export const takenFee = (taken: Pick<Activity, "amount_msat" | "fee_msat">): string | null => (taken.fee_msat > 0 ? `Fee ${exactFee(taken.fee_msat, taken.amount_msat)}` : null);

/** Whether a note is still out there, to be shown or taken back: only a waiting one with its text. */
export const isWaiting = (item: Pick<BearerItem, "state" | "text">): boolean => item.state === "waiting" && item.text !== null;

/** Newest first. */
export const newestFirst = (items: readonly BearerItem[]): BearerItem[] => [...items].sort((a, b) => b.created_at - a.created_at);

/** Which of `count` frames shows at `tick`: each in turn, round and round; the only one always. */
export const frameIndex = (tick: number, count: number): number => (count <= 1 ? 0 : ((tick % count) + count) % count);

/** What the scanner does with the text of one frame, once `bearer_scan` has read it. */
export type Verdict =
  /** Not part of an animated code: the single-shot path, the text as read. */
  | { keep: false; text: string }
  /** More frames to read: keep scanning, saying how far it is. */
  | { keep: true; said: string }
  /** Stop scanning and say what is wrong. */
  | { keep: false; problem: string };

export function verdictOf(text: string, read: ScanRead): Verdict {
  switch (read.type) {
    case "not_a_frame":
      return { keep: false, text };
    case "progress":
      return { keep: true, said: readingWords(read.percent) };
    case "complete":
      return { keep: false, text: read.text };
    case "invalid":
      return { keep: false, problem: read.reason };
  }
}

/** What `bearer_scan` makes of a frame; a wallet that cannot read frames leaves the text to be read once, as any scan. */
export async function readFrame(call: (method: string, args: Record<string, unknown>) => Promise<unknown>, text: string): Promise<Verdict> {
  try {
    return verdictOf(text, (await call("bearer_scan", { text })) as ScanRead);
  } catch {
    return { keep: false, text };
  }
}

/** How taking a note, or taking it back, came out. */
export type Taken = { type: "taken"; activity: Activity } | { type: "claimed" } | { type: "failed"; failure: Failure };

/** Run `work` (`take_bearer` or `recover_bearer`): someone having taken the note first is told apart from a failure. */
export async function attemptTake(work: () => Promise<Activity>): Promise<Taken> {
  try {
    return { type: "taken", activity: await work() };
  } catch (e) {
    const failure = failureOf(e);
    return failure.kind === "bearer_claimed" ? { type: "claimed" } : { type: "failed", failure };
  }
}

/** Said beside a small code: it is money in the open until taken, and the note itself needs no relay. */
export const BEARER_DROP_WARNING = "Anyone with this code can take the money until it is taken. The note's own code, text and tap still work without relays.";

/** Said to whoever reads a small code, before any relay is asked: fetching tells the relays this device's address. */
export const dropFetchWords = (relays: string[]): string =>
  `A bearer note was left on ${dropHosts(relays).join(", ") || "relays"}. Fetching it tells ${relays.length === 1 ? "that relay" : "those relays"} this device's address.`;

/** The relays as hosts only, each once. */
export const dropHosts = (relays: string[]): string[] => [...new Set(relays.map(host))];

/** When the relays may forget a small code, as `Kept on relays until Dec 26`. */
export function dropExpiry(expiresAt: number): string {
  const at = new Date(expiresAt * 1000);
  const sameYear = at.getFullYear() === new Date().getFullYear();
  return `Kept on relays until ${at.toLocaleDateString("en-US", { month: "short", day: "numeric", ...(sameYear ? {} : { year: "numeric" }) })}`;
}

/** A small code made, or why not. */
export type Dropped = { type: "dropped"; code: BearerDropCode } | { type: "failed"; failure: Failure };

/** Leave note `id` on relays, encrypted (`bearer_drop`): every call leaves it again. */
export async function attemptDrop(work: () => Promise<BearerDropCode>): Promise<Dropped> {
  try {
    return { type: "dropped", code: await work() };
  } catch (e) {
    return { type: "failed", failure: failureOf(e) };
  }
}

/** A small code fetched, or why not. */
export type Fetched = { type: "fetched"; scanned: BearerScanned } | { type: "failed"; failure: Failure };

/** Fetch the note a small code names (`open_bearer_drop`): what comes back is a bearer note, or it is a failure. */
export async function attemptFetch(work: () => Promise<Scanned>): Promise<Fetched> {
  try {
    const scanned = await work();
    if (scanned.type === "bearer") return { type: "fetched", scanned };
    return { type: "failed", failure: { kind: "invalid", message: "The relays gave no bearer note for this code." } };
  } catch (e) {
    return { type: "failed", failure: failureOf(e) };
  }
}
