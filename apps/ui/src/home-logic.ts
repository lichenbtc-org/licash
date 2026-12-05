// What Home says of the wallet, apart from how it draws it: the total and
// how much of it is protected (Home.kt `Total`, Words.kt `Protection`), and
// the one line of what is going on (Glance.kt).

import { keyOf } from "./everyday";
import { msat } from "./format";
import type { Activity, Balance, Contract } from "./types";

// ---- Total and protection ----

/** All the wallet holds, in msat: notes, bitcoin, and its reserves in vaults (Format.kt `Balance.total`). */
export const totalMsat = (b: Balance): number => b.notes_msat + b.notes_pending_msat + (b.onchain + b.moving + b.opening + b.reserved) * 1000;

/** Of the total, what hubs owe on their word alone: the notes no vault covers (Format.kt `Balance.credit`). */
export const creditMsat = (b: Balance): number => Math.max(0, b.notes_msat + b.notes_pending_msat - b.covered_msat);

export type Shield = "all" | "none" | "some";

export interface Held {
  protected: number;
  open: number;
}

/** How much of `b` is protected, in msat (Words.kt `protection`). */
export function held(b: Balance): Held {
  const credit = creditMsat(b);
  return { protected: totalMsat(b) - credit, open: credit };
}

/** What is not protected as said: a part of a sat beside protected money is not (Words.kt `exposed`). */
const exposedOf = (h: Held): number => (h.protected > 0 && h.open < 1000 ? 0 : h.open);

/** None while nothing is held: nothing to say of it. */
export function shieldOf(h: Held): Shield | null {
  if (h.protected + h.open === 0) return null;
  if (exposedOf(h) === 0) return "all";
  if (h.protected === 0) return "none";
  return "some";
}

/** The protected share in whole percent: never 0 with some protected nor 100 with some not (Words.kt `percent`). */
export function percentOf(h: Held): number {
  const exposed = exposedOf(h);
  const counted = h.protected + exposed;
  if (counted === 0) return 0;
  const rounded = Math.floor((h.protected * 100) / counted + 0.5);
  if (h.protected > 0 && rounded === 0) return 1;
  if (exposed > 0 && rounded === 100) return 99;
  return rounded;
}

/** The words under the gauge (Words.kt `Protection.label`). */
export function protectionLabel(h: Held): string | null {
  switch (shieldOf(h)) {
    case null:
      return null;
    case "all":
      return "Protected";
    case "none":
      return "Not protected";
    case "some":
      return `${percentOf(h)}% protected`;
  }
}

/** The gauge's filled share, 0 to 1 (VaultGauge). */
export function gaugeShare(h: Held): number {
  return shieldOf(h) === "all" ? 1 : percentOf(h) / 100;
}

/** The balance's digits in sat, up to three decimals for a part of one (Format.kt `msatDigits`). */
export function msatDigits(amount: number): string {
  const whole = Math.floor(amount / 1000);
  const rest = Math.round(amount % 1000);
  const head = whole.toLocaleString("en-US");
  return rest === 0 ? head : `${head}.${String(rest).padStart(3, "0").replace(/0+$/, "")}`;
}

/** The figure's size class: smaller once long, to stay on one line (Home.kt `Total`). */
export const figureSize = (figure: string): "large" | "medium" | "small" => (figure.length <= 9 ? "large" : figure.length <= 11 ? "medium" : "small");

// ---- What is going on ----

/** A line under way for longer than this is left out of Home: a week (Watch.kt `STALE_SECS`). */
export const STALE_SECS = 7 * 24 * 3600;

export type Glance =
  /** One payment under way: itself, on a tap. `coming`: on Bitcoin, in no block yet. */
  | { type: "one"; text: string; activity: Activity; coming: boolean }
  /** Several under way: the history, on a tap. */
  | { type: "many"; text: string; count: number }
  /** A vault being set up at `hub`: where the money is, on a tap. */
  | { type: "protecting"; text: string; hub: string }
  /** The last look for payments fell short: `reason`, on a tap. */
  | { type: "behind"; text: string; reason: string };

/** What a payment under way is doing, with its amount (Glance.kt `doing`). */
export function doing(a: Pick<Activity, "kind" | "amount_msat">, coming: boolean): string {
  if (coming) return `Receiving ${msat(a.amount_msat)}`;
  switch (a.kind) {
    case "sent":
    case "lightning":
    case "payout":
      return `Sending ${msat(a.amount_msat)}`;
    case "received":
    case "invoice":
    case "moved":
    case "funded":
    case "onchain":
    case "closed":
      return `Receiving ${msat(a.amount_msat)}`;
    case "swap":
      return `Moving ${msat(a.amount_msat)}`;
    case "contract":
      return "Opening a vault";
    case "optimized":
      return "Optimizing notes";
  }
}

/** The hub a vault is being set up at, as far as the wallet says: one opening that reports its steps. */
export const openingHub = (contracts: Contract[]): string | null => contracts.find((c) => c.state.type === "opening" && c.step !== null)?.hub ?? null;

/** A deposit whose own payment on Bitcoin was never sent (Watch.kt `unpaid`): `moved` lines to read the details of. */
export const maybeUnpaid = (a: Activity): boolean => a.kind === "moved" && a.state === "pending";

export interface GlanceInput {
  /** Payments on Bitcoin seen coming, in no block yet. */
  incoming: Activity[];
  history: Activity[];
  contracts: Contract[];
  /** The `moved` lines (by {@link keyOf}) whose payment on Bitcoin was never sent. */
  unpaid: ReadonlySet<string>;
  /** What the last look for payments fell short of, if it did. */
  problem: string | null;
  /** Seconds since 1970. */
  now: number;
}

/**
 * What Home says is going on, in one line at most: a payment under way
 * before anything else, then a vault being set up, then what kept the
 * last look short; nothing going on, nothing said (Glance.kt `glance`).
 * Left out: a line under way for longer than a week, and a deposit whose
 * payment on Bitcoin was never sent; the history keeps both.
 */
export function glance(input: GlanceInput): Glance | null {
  const opening = openingHub(input.contracts);
  const opened = new Set(input.contracts.filter((c) => c.state.type === "opening").map((c) => c.id));
  const coming = input.incoming.map((a): Glance & { type: "one" } => ({ type: "one", text: doing(a, true), activity: a, coming: true }));
  const under = input.history
    .filter((a) => a.state === "pending" && (a.at ?? input.now) > input.now - STALE_SECS && !input.unpaid.has(keyOf(a)))
    // While a vault is being opened, its line shows as Protecting, its steps on a tap.
    .filter((a) => !(opening !== null && a.kind === "contract" && opened.has(a.id)))
    .map((a): Glance & { type: "one" } => ({ type: "one", text: doing(a, false), activity: a, coming: false }));
  const lines = [...coming, ...under];
  if (lines.length === 1) return lines[0]!;
  if (lines.length > 1) return { type: "many", text: `${lines.length} in progress`, count: lines.length };
  if (opening !== null) return { type: "protecting", text: "Opening a vault", hub: opening };
  if (input.problem) return { type: "behind", text: "Not up to date", reason: input.problem };
  return null;
}
