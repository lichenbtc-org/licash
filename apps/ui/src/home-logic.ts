// What Home says of the wallet, apart from how it draws it: the total and
// how much of it is protected (Home.kt `Total`, Words.kt `Protection`), and
// the one line of what is going on (Glance.kt).

import { keyOf, LEAST_PAYOUT, netOf, shownHistory } from "./everyday";
import { digits, msat, msatDigits, sat } from "./format";
import type { Activity, Balance, Connection, Contract, Scan, TorStatus } from "./types";

// ---- Total and protection ----

/** All the wallet holds, in msat: notes, bitcoin, and its reserves in vaults (Format.kt `Balance.total`). */
export const totalMsat = (b: Balance): number => b.notes_msat + b.notes_pending_msat + (b.onchain + b.moving + b.opening + b.reserved + b.returning) * 1000;

/** Said before the wallet is deleted: what brings it back, never more than is sure (Settings.kt `DELETE_SAYS`). */
export const DELETE_SAYS = "Only a backup brings it back. The recovery words alone may not bring back everything.";

/** What the wallet about to be deleted holds, its contracts not over counted; null of an empty one (Settings.kt `deleteHolds`). */
export function deleteHolds(b: Balance | null, contracts: Contract[]): string | null {
  const open = contracts.filter((c) => c.state.type !== "closed" && c.state.type !== "failed").length;
  const held = [b && totalMsat(b) > 0 ? msat(totalMsat(b)) : null, open ? `${open} ${open === 1 ? "contract" : "contracts"}` : null].filter((x) => x !== null);
  return held.length ? `This wallet holds ${held.join(" and ")}.` : null;
}

/** Of the total, what hubs owe on their word alone: the notes no vault covers (Format.kt `Balance.credit`). */
export const creditMsat = (b: Balance): number => Math.max(0, b.notes_msat + b.notes_pending_msat - b.covered_msat);

export type Shield = "all" | "none" | "some";

export interface Held {
  protected: number;
  open: number;
  /** Bitcoin onchain is all the wallet holds: nothing is in Licash yet, so nothing is protected nor on credit (Words.kt `Protection.onchainOnly`). */
  onchainOnly?: boolean;
}

/** What Home says of a wallet holding bitcoin onchain and nothing in Licash: it is not protected, it is not in Licash. */
export const HELD_ONCHAIN = "Held onchain";

export const COMING_BACK_ONCHAIN = "Coming back onchain";
export const ON_ITS_WAY = "On its way";
export const AVAILABLE_IN_LICASH = "Available in Licash";

/** What Home says under its figure while no note is held and bitcoin is coming back from a close or on its way in, so the figure never reads as lost; null otherwise (Words.kt `headline`). */
export function headlineLabel(b: Balance): string | null {
  if (held(b).onchainOnly || b.notes_msat + b.notes_pending_msat !== 0) return null;
  if (b.returning > 0) return COMING_BACK_ONCHAIN;
  if (b.moving + b.opening > 0) return ON_ITS_WAY;
  return null;
}

/** Home's big figure, in sat, and the words under it: none for bitcoin held onchain, which its own row says (Words.kt `headline`). */
export function headline(b: Balance): { figure: string; label: string | null } {
  if (held(b).onchainOnly) return { figure: digits(b.onchain), label: null };
  const where = headlineLabel(b);
  if (where) return { figure: msatDigits(totalMsat(b)), label: where };
  return { figure: msatDigits(b.notes_msat), label: AVAILABLE_IN_LICASH };
}

/** How much of `b` is protected, in msat (Words.kt `protection`). */
export function held(b: Balance): Held {
  const credit = creditMsat(b);
  const onchainOnly = b.onchain > 0 && b.notes_msat + b.notes_pending_msat === 0 && b.covered_msat === 0 && b.opening === 0 && b.reserved === 0 && b.returning === 0;
  return { protected: totalMsat(b) - credit, open: credit, onchainOnly };
}

/** What is not protected as said: under the least payout beside protected money, none (Words.kt `exposed`). */
const exposedOf = (h: Held): number => (h.protected > 0 && h.open < LEAST_PAYOUT * 1000 ? 0 : h.open);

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
      return h.onchainOnly ? HELD_ONCHAIN : "Protected";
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
  /** `amount` sat coming back onchain from contracts closed early, no coin of it found yet: the onchain page, on a tap. */
  | { type: "returning"; text: string; amount: number }
  /** A vault being set up at `hub`: where the money is, on a tap. */
  | { type: "protecting"; text: string; hub: string }
  /** The last look for payments fell short: `reason`, on a tap. */
  | { type: "behind"; text: string; reason: string };

/** What a payment under way is doing, with its amount (Glance.kt `doing`). */
export function doing(a: Pick<Activity, "kind" | "amount_msat"> & Partial<Pick<Activity, "fee_msat">>, coming: boolean): string {
  if (coming) return `Receiving ${msat(a.amount_msat)}`;
  switch (a.kind) {
    case "sent":
    case "lightning":
    case "payout":
    case "sent_onchain":
      return `Sending ${msat(a.amount_msat)}`;
    case "received":
      return `Receiving ${msat(netOf(a))}`;
    case "invoice":
    case "moved":
    case "funded":
    case "onchain":
    case "closed":
      return `Receiving ${msat(a.amount_msat)}`;
    case "swap":
      return `Moving ${msat(a.amount_msat)}`;
    case "contract":
      return "Opening a contract";
    case "refreshed":
      return "Refreshing your balance";
    case "hub_backup":
      return "Hub backup";
    case "bearer":
      return "Making a bearer note";
    case "sent_to_self":
      return "Paying yourself";
    case "dust_donation":
      return `Donating ${msat(a.amount_msat)}`;
  }
}

/** The hub a vault is being set up at, as far as the wallet says: one opening that reports its steps. */
export const openingHub = (contracts: Contract[]): string | null => contracts.find((c) => c.state.type === "opening" && c.step !== null)?.hub ?? null;

/** Of what is protected, what is `bitcoin` held, what `contracts` cover, what is `reserved` in them and what is `opening`, on its way into a contract: in msat (Words.kt `SafeSplit`). */
export interface SafeSplit {
  bitcoin: number;
  contracts: number;
  reserved: number;
  opening: number;
}

/** A protected part split into its reserves in contracts, what is on Bitcoin (`onBitcoin` at most), what is being opened (`opening` at most, of the rest) and what contracts cover (Words.kt `safeSplit`). */
export function safeSplit(p: { protected: number; reserved: number }, onBitcoin: number, opening = 0): SafeSplit {
  const own = p.protected - p.reserved;
  const bitcoin = Math.min(own, onBitcoin);
  const coming = Math.min(own - bitcoin, opening);
  return { bitcoin, contracts: own - bitcoin - coming, reserved: p.reserved, opening: coming };
}

/** What the money paying a contract being opened is called, apart from what is onchain (Words.kt `OPENING_ROW`). */
export const OPENING_ROW = "Opening";

/** What the money coming back from contracts closed early is called, apart from what is onchain (Words.kt `RETURNING_ROW`). */
export const RETURNING_ROW = "Coming back";

/** The bitcoin on its way, apart from what is onchain: what a contract being opened takes, what is being added to the balance, or what contracts closed early return, in sat; null if none (Words.kt `onTheWay`). */
export function onTheWay(b: { moving: number; opening: number; returning?: number }, opening: boolean): { label: string; amount: number } | null {
  const returning = b.returning ?? 0;
  const amount = b.moving + b.opening + returning;
  if (amount === 0) return null;
  if (amount === returning) return { label: RETURNING_ROW, amount };
  return { label: opening ? OPENING_ROW : "Being added", amount };
}

/** The rows of the Onchain page that explain its total: label, sat and test id, those holding nothing left out; `coming` is what is on its way in, in sat (Words.kt `onchainRows`). */
export function onchainRows(b: Balance, coming: number): [string, number, string][] {
  const rows: [string, number, string][] = [
    ["In your wallet", b.onchain, "kept"],
    ["Of it, going into your contract", b.opening_coins, "into-contract"],
    ["Of it, kept for fees", b.fees, "fees"],
    ["Being added", b.moving, "moving"],
    ["Change coming back", b.opening, "change"],
    ["Coming back from contracts", b.returning, "returning"],
    ["Arriving", coming, "coming"],
  ];
  return rows.filter((r) => r[1] > 0);
}

/** Whether a contract is being set up: opening or confirming (Words.kt `settingUpContract`). */
export const settingUpContract = (contracts: Contract[]): boolean => contracts.some((c) => c.state.type === "opening" || c.state.type === "confirming");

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
  /** Sat coming back onchain from contracts closed early (`Balance.returning`). */
  returning?: number;
  /** Advanced mode: notes being kept in shape are told too. */
  advanced: boolean;
  /** Seconds since 1970. */
  now: number;
}

/**
 * What Home says is going on, in one line at most: a payment under way
 * before anything else, then what comes back from contracts closed early, then a vault being set up, then what kept the
 * last look short; nothing going on, nothing said (Glance.kt `glance`).
 * Left out: a line under way for longer than a week, and a deposit whose
 * payment on Bitcoin was never sent; the history keeps both.
 */
export function glance(input: GlanceInput): Glance | null {
  const opening = openingHub(input.contracts);
  const opened = new Set(input.contracts.filter((c) => c.state.type === "opening").map((c) => c.id));
  const coming = input.incoming.map((a): Glance & { type: "one" } => ({ type: "one", text: doing(a, true), activity: a, coming: true }));
  const under = shownHistory(input.history, input.advanced)
    // A hub backup, like a refresh, is told in advanced mode only, though its line is always in the history.
    .filter((a) => input.advanced || a.kind !== "hub_backup")
    // A bearer note waiting is money in limbo for as long as its owner leaves it: not under way.
    .filter((a) => a.state === "pending" && a.kind !== "bearer" && (a.at ?? input.now) > input.now - STALE_SECS && !input.unpaid.has(keyOf(a)))
    // While a vault is being opened, its line shows as Protecting, its steps on a tap.
    .filter((a) => !(opening !== null && a.kind === "contract" && opened.has(a.id)))
    .map((a): Glance & { type: "one" } => ({ type: "one", text: doing(a, false), activity: a, coming: false }));
  const lines = [...coming, ...under];
  if (lines.length === 1) return lines[0]!;
  if (lines.length > 1) return { type: "many", text: `${lines.length} in progress`, count: lines.length };
  if (input.returning) return { type: "returning", text: `Returning ${sat(input.returning)} onchain`, amount: input.returning };
  if (opening !== null) return { type: "protecting", text: "Opening a contract", hub: opening };
  if (input.problem) return { type: "behind", text: "Not up to date", reason: input.problem };
  return null;
}

// ---- A new wallet's first catching up (Sync.kt `stages`, `firstCatchingUp`, `said`) ----

export type CatchProgress = "done" | "doing" | "waiting";

/** A step of catching up with Bitcoin: what it is, where it stands, what it is doing in a few words, and how far (0 to 1) when what it counts to is known. */
export interface CatchStage {
  name: string;
  state: CatchProgress;
  detail: string;
  fraction: number | null;
}

export const TOR_STEP = "Tor";
export const BITCOIN_STEP = "Bitcoin";
export const PAYMENTS_STEP = "Your payments";
const NEXT_BLOCK = "checking block";

/** How far `done` is of the way from `from` to `to`, if that way is known and `done` is on it. */
export const fractionOf = (from: number, done: number, to: number): number | null => (to > from && done >= from && done <= to ? (done - from) / (to - from) : null);

const shown = (f: number | null): string => (f === null ? "" : ` (${Math.floor(f * 100)}%)`);

/**
 * The steps of catching up for the desktop wallet, in their order: Tor if on,
 * Bitcoin as its connection says, then the wallet's payments, looked for
 * block by block. A step waits for the one before it. (The Android app's
 * light client has more steps, headers and filters: a desktop reads Bitcoin
 * through a chain source, which says only how it stands.)
 */
export function catchStages(input: { tor: boolean; torStatus: TorStatus | null; connections: Connection[]; scan: Scan | null }): CatchStage[] {
  const out: CatchStage[] = [];
  let before = true;
  // A step waiting says so, not where it would be.
  const add = (name: string, done: boolean, doing: string, finished: string, fraction: number | null = null, waiting = "Waiting") => {
    const state: CatchProgress = !before ? "waiting" : done ? "done" : "doing";
    out.push({ name, state, detail: state === "done" ? finished : state === "doing" ? doing : waiting, fraction: state === "doing" ? fraction : null });
    before = before && done;
  };
  if (input.tor) {
    const t = input.torStatus;
    const doing = !t ? "Starting" : t.blocked ? `Stuck: ${t.blocked}` : t.summary;
    add(TOR_STEP, t?.ready === true, doing, "Connected", t ? t.percent / 100 : null);
  }
  const bitcoin = input.connections.find((c) => c.kind === "bitcoin");
  add(BITCOIN_STEP, !bitcoin || bitcoin.state === "ok", bitcoin?.detail ?? "Looking for Bitcoin", "Up to date");
  const scan = input.scan;
  if (!scan) {
    add(PAYMENTS_STEP, false, "Starting", "");
    return out;
  }
  const from = scan.from >= 1 && scan.from <= scan.next ? scan.from : scan.next;
  const reachable = scan.height;
  const looked = scan.next > reachable;
  const fraction = fractionOf(from, scan.next, reachable + 1);
  const doing = `Block ${digits(scan.next)} of ${digits(reachable)}, ${digits(reachable - scan.next + 1)} to go${shown(fraction)}`;
  add(PAYMENTS_STEP, looked, doing, `Up to date${scan.tweaks ? "" : ", silent payments not looked for"}`, looked ? null : fraction);
  return out;
}

/** Whether the wallet is behind Bitcoin: its chain source not up to date, or its payments not looked for up to the chain's tip, with a hub or without one (Watch.kt `behind`). */
export function behindBitcoin(input: { connections: Connection[]; scan: Scan | null }): boolean {
  const bitcoin = input.connections.find((c) => c.kind === "bitcoin");
  if (bitcoin && bitcoin.state !== "ok") return true;
  return !input.scan || input.scan.next <= input.scan.height;
}

/** Whether a step is under way, the wallet catching up. */
export const catchingUp = (stages: CatchStage[]): boolean => stages.some((s) => s.state !== "done");

/** Whether Home shows each step of catching up: a new wallet's first only, later ones told by the connections dot. */
export const firstCatchingUp = (stages: CatchStage[], caughtUp: boolean, historyEmpty: boolean): boolean => !caughtUp && historyEmpty && catchingUp(stages);

/** A step under way in a few plain words; in advanced mode, its name and where it is. */
export function catchSaid(stage: CatchStage, developer: boolean): string {
  if (developer) return `${stage.name}: ${stage.detail}`;
  if (stage.state === "waiting") return "Waiting for Tor";
  if (stage.name === TOR_STEP) return stage.detail;
  if (stage.name === PAYMENTS_STEP && stage.detail.includes(NEXT_BLOCK)) return "Checking the newest block";
  if (stage.name === PAYMENTS_STEP) return `Looking for your payments${shown(stage.fraction)}`;
  return `Catching up with Bitcoin${shown(stage.fraction)}`;
}
