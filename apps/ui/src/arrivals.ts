// What arrived since the last look at the history: money in that settled,
// and coins on their way. Pure: the component that watches (cheer.tsx)
// keeps the `seen` set between looks and tells what this finds.
//
// The first look after the wallet opens announces nothing: what is there
// then is old. A line is told once, by its `kind:id`, however often the
// history is read again (a rescan finding the same coin, a reload).

import { keyOf, netOf } from "./everyday";
import { msat } from "./format";
import type { Activity } from "./types";

/** Money in that settled: a payment taken, an invoice paid to the wallet, a coin found onchain. */
export function isArrival(a: Activity): boolean {
  return a.state === "done" && (a.kind === "received" || a.kind === "invoice" || a.kind === "onchain");
}

export interface Arrivals {
  /** Everything told so far: pass it to the next look. */
  seen: Set<string>;
  /** The money that arrived since, the oldest first. */
  arrived: Activity[];
  /** Coins on their way onchain, not told of before. */
  coming: Activity[];
}

const comingKey = (a: Activity) => `incoming:${a.id}`;

/**
 * What is new in `history` and `incoming` against `seen`, null on the first
 * look. A line still pending is not told, and told when it settles.
 */
export function arrivalsSince(seen: ReadonlySet<string> | null, history: readonly Activity[], incoming: readonly Activity[]): Arrivals {
  const next = new Set(seen ?? []);
  const arrived: Activity[] = [];
  const coming: Activity[] = [];
  for (const a of history) {
    if (isArrival(a) && !next.has(keyOf(a))) {
      next.add(keyOf(a));
      arrived.push(a);
    }
  }
  for (const a of incoming) {
    if (!next.has(comingKey(a))) {
      next.add(comingKey(a));
      coming.push(a);
    }
  }
  arrived.sort((x, y) => (x.at ?? 0) - (y.at ?? 0));
  // The first look: all of it is old.
  return seen === null ? { seen: next, arrived: [], coming: [] } : { seen: next, arrived, coming };
}

const total = (lines: readonly Activity[]) => lines.reduce((sum, a) => sum + netOf(a), 0);

/** What is said of money in, Android's words: `Received 1,000 sat`, or `1,000 sat arrived onchain` for coins alone. Amount only, no names or notes. */
export function arrivedText(lines: readonly Activity[]): string {
  const sum = msat(total(lines));
  return lines.length > 0 && lines.every((a) => a.kind === "onchain") ? `${sum} arrived onchain` : `Received ${sum}`;
}

/** What is said of coins on their way. */
export function comingText(lines: readonly Activity[]): string {
  return `${msat(total(lines))} on its way onchain`;
}
