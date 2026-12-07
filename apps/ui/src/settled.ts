// What finished while the app was open, said over the screen as money in is
// (Watch.kt `look`, `settled`, `finishedWords`; Engine.kt's notices): a line
// of the history that was under way and is done or failed, and the vaults
// opening that were signed or not. Pure: the component that watches
// (arrivals-view.tsx) keeps what was under way between looks.
//
// The first look after the wallet opens finds nothing finished: what is there
// then is old. A line is told once, by its `kind:id`, kept across a reload.

import { keyOf } from "./everyday";
import { msat, shortHost } from "./format";
import type { Activity, Contract } from "./types";
import { openFailure } from "./vault-logic";

/** A line finished, in words, `failed` said of one that did: none for those not told of (Watch.kt `finishedWords`). */
export function finishedWords(a: Activity): string | null {
  const amount = msat(a.amount_msat);
  if (a.state === "pending") return null;
  if (a.state === "done") {
    switch (a.kind) {
      case "sent":
        return `Sent ${amount}`;
      case "lightning":
        return `Paid ${amount} over Lightning`;
      case "payout":
      case "sent_onchain":
        return `Sent ${amount} onchain`;
      case "swap":
        return `Moved ${amount} between hubs`;
      case "moved":
        return `${amount} added to your balance`;
      case "invoice":
        return `Received ${amount} over Lightning`;
      case "contract":
        return "Contract live";
      default:
        return null;
    }
  }
  const failed: Partial<Record<Activity["kind"], string>> = {
    sent: `Sending ${amount}`,
    lightning: `Paying ${amount} over Lightning`,
    payout: `Sending ${amount} onchain`,
    sent_onchain: `Sending ${amount} onchain`,
    swap: `Moving ${amount} between hubs`,
    moved: `Adding ${amount} to your balance`,
    invoice: `Receiving ${amount} over Lightning`,
    contract: "Opening a contract",
  };
  const words = failed[a.kind];
  return words ? `${words} failed` : null;
}

/** What is said, and whether it is good news (a check, a buzz) or bad (a line, a firmer buzz). */
export interface Told {
  text: string;
  failed: boolean;
  /** The line it is of, which a tap opens. */
  line: Activity | null;
}

/** What to tell, in sight, of a line that finished (Watch.kt `settled`): its words, and for a failure where to read why. */
export function settled(a: Activity): Told | null {
  const words = finishedWords(a);
  if (words === null) return null;
  return a.state === "failed" ? { text: `${words}: see History for why`, failed: true, line: a } : { text: words, failed: false, line: a };
}

/** What to tell of a line finished, in a system notification: amounts only, never why one failed (Watch.kt `news`). */
export function news(a: Activity): string | null {
  const words = finishedWords(a);
  return words === null ? null : a.state === "failed" ? `${words}: open Licash for why` : words;
}

/** The lines under way now, by key. */
export const under = (history: readonly Activity[]): Set<string> => new Set(history.filter((a) => a.state === "pending").map(keyOf));

/**
 * The lines finished since the last look, those that were under way
 * (`before`; null at the first look: none finished). A Lightning invoice
 * paid and its notes taken at once, never seen under way, finishes too if not
 * `seen` (all the keys told of or looked at before) (Watch.kt `look`).
 * `told` are skipped, whatever else.
 */
export function finishedSince(history: readonly Activity[], before: ReadonlySet<string> | null, seen: ReadonlySet<string> | null, told: ReadonlySet<string>): Activity[] {
  if (before === null) return [];
  return history.filter((a) => a.state !== "pending" && !told.has(keyOf(a)) && (before.has(keyOf(a)) || (seen !== null && a.kind === "invoice" && !seen.has(keyOf(a)))));
}

/** What a vault being opened comes to, once signed or not (Engine.kt `openContract`): told once, by its id and state. */
export function vaultNotices(before: ReadonlyMap<string, string> | null, contracts: readonly Contract[]): Told[] {
  if (before === null) return [];
  const out: Told[] = [];
  for (const c of contracts) {
    const was = before.get(c.id);
    if (was === undefined || was === c.state.type) continue;
    // Opening, then signed: waiting for its funding to confirm; or failed.
    if (was === "opening" && (c.state.type === "confirming" || c.state.type === "protecting")) {
      out.push({ text: `Contract opened at ${shortHost(c.hub)}: on once confirmed`, failed: false, line: null });
    } else if (was === "opening" && c.state.type === "failed") {
      out.push({ text: `Contract not opened. ${openFailure(c.state.reason)}`, failed: true, line: null });
    }
  }
  return out;
}

/** The states of `contracts` by id, to compare at the next look. */
export const stateOf = (contracts: readonly Contract[]): Map<string, string> => new Map(contracts.map((c) => [c.id, c.state.type]));
