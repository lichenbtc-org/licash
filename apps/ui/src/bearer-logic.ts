// What bearer notes decide without a screen: the words of where one stands,
// the order of the list, which frame of an animated code is shown, and what
// the scanner does with what `bearer_scan` made of a frame.

import { failureOf } from "./core";
import type { Activity, BearerItem, BearerState, Failure, ScanRead } from "./types";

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
