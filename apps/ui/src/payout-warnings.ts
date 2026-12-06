// A payout whose provider sent its coin must be claimed before a block, or the
// provider may take its coin back and the payout fails. An app that is not
// looking says so as that block nears (Watch.kt `nearing`, Engine.kt: told once
// per payout, out of sight). Nothing here draws or asks.

import { keyOf } from "./everyday";
import { digits } from "./format";
import type { Activity, Details } from "./types";

/** Blocks before a payout's deadline to warn at: about two hours (Watch.kt `WARN_BLOCKS`). */
export const WARN_BLOCKS = 12;

/** The payouts under way, which are the ones whose details say anything of a deadline. */
export const underWay = (history: Activity[]): Activity[] => history.filter((a) => a.kind === "payout" && a.state === "pending");

/**
 * The payouts whose provider sent its coin, not claimed yet within `WARN_BLOCKS`
 * of the block to claim it by: that block, by activity key. Past it, the
 * provider may take its coin back and the payout fails. `details` is what each
 * line says (by key), `height` the chain's, 0 if unknown.
 */
export function nearing(history: Activity[], details: ReadonlyMap<string, Details>, height: number): Map<string, number> {
  const near = new Map<string, number>();
  for (const a of underWay(history)) {
    const d = details.get(keyOf(a));
    if (d?.type !== "payout") continue;
    const steps = d.progress;
    if (steps.claim_by === null) continue;
    const tip = Math.max(steps.tip, height);
    if (steps.coin !== null && steps.claim === null && tip + WARN_BLOCKS >= steps.claim_by) near.set(keyOf(a), steps.claim_by);
  }
  return near;
}

/**
 * What to say of a payout to claim by block `by` (Engine.kt's words), where the app claims it only once open: Android's "once open with a connection",
 * and, where this app is not open or hidden to watch, the same said as what to do.
 */
export const warningText = (by: number, watching: boolean): string =>
  `An onchain payment must be claimed by block ${digits(by)}, or it fails. ${watching ? "Licash claims it once open with a connection." : "Open Licash with a connection to claim it."}`;

/** The keys to keep as warned: those told of, of payouts still under way (Engine.kt: `warned intersect under`), so a new payout is warned of again. */
export const stillWarned = (warned: ReadonlySet<string>, history: Activity[]): Set<string> => {
  const under = new Set(underWay(history).map(keyOf));
  return new Set([...warned].filter((k) => under.has(k)));
};
