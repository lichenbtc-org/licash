// What the vault pages say, worked out from what the wallet answers:
// a vault as a card (Words.kt `cover`, `forcing`, `setup`), how much of
// a hub's notes it covers (Coverage.kt), the fees a forced close warns of
// (Protect.kt), what the funding guide says (Funding.kt) and Home's next
// step about vaults (NextStep.kt). Nothing here draws or asks.

import { LEAST_PAYOUT } from "./everyday";
import { digits, msat, msatGroup, sat } from "./format";
import type {
  Balance,
  Contract,
  ContractExit,
  ContractRange,
  ContractSafety,
  ExitStep,
  FeeCheck,
  ForceCloseFees,
  Holding,
  Hub,
  Network,
  NoOffer,
  Notes,
  OpeningStep,
  Recovery,
  RecoveryStep,
  RecoveryStepKind,
  Transfer,
} from "./types";

// ---- Time in blocks ----

/** Seconds a block takes: Bitcoin's ten minutes, Mutinynet's thirty seconds. */
export const blockSeconds = (network: Network | null): number => (network === "mutinynet" ? 30 : 600);

/** `blocks` as the time they take, the unit that fits (Words.kt `span`). */
export function blocksSpan(blocks: number, blockSecs = 600): string {
  const seconds = blocks * blockSecs;
  if (blocks <= 0) return "now";
  if (seconds < 60) return `${seconds} sec`;
  if (seconds < 3600) return `${Math.floor((seconds + 30) / 60)} min`;
  const hours = Math.floor((seconds + 1800) / 3600);
  if (hours < 48) return hours === 1 ? "1 hour" : `${hours} hours`;
  return `${Math.floor((seconds + 43_200) / 86_400)} days`;
}

/** How long a forced close's claim has to be in a block: `blocks` more (`span` of them), not known, or none left (Words.kt `PublishWindow`). */
export type PublishWindow = { kind: "left"; blocks: number; span: string } | { kind: "unknown" } | { kind: "passed" };

/** A claim's last safe block `publishBy` at the chain's `height` (0: not known); not known either where the wallet could not read the contract's terms (Words.kt `publishWindow`). */
export function publishWindow(publishBy: number | null | undefined, height: number, blockSecs: number): PublishWindow {
  if (publishBy == null || height <= 0) return { kind: "unknown" };
  const blocks = publishBy - height;
  return blocks <= 0 ? { kind: "passed" } : { kind: "left", blocks, span: blocksSpan(blocks, blockSecs) };
}

/** What the fee sheet says of the time a claim has to be in a block (Protect.kt `publishWindowSays`). */
export function publishWindowSays(window: PublishWindow): string {
  switch (window.kind) {
    case "left":
      return `It must be in a block within about ${window.span} (${window.blocks === 1 ? "1 block" : `${window.blocks.toLocaleString("en-US")} blocks`}), or the close fails and what it claimed is lost.`;
    case "unknown":
      return "It must be in a block soon, or the close fails and what it claimed is lost. How long is left is not known: allow it now.";
    case "passed":
      return "Its time has run out: the hub can now take back what it claimed, and the close fails if it does. It can still get in a block first: allow it now.";
  }
}

/**
 * A timelock's block `height`, for advanced mode: the block, then, from the
 * `tip` the chain reached (0 if not yet known: the block alone), `blockSecs` a
 * block, about when it comes and how long until then: `Block 912,345 · about
 * Dec 3, 2:20 PM · in 6 days`. Once reached, `Block 912,345 · passed` (Words.kt `atBlock`).
 */
export function atBlock(height: number, tip: number, blockSecs: number, now: number): string {
  const block = `Block ${digits(height)}`;
  if (tip <= 0) return block;
  const left = height - tip;
  if (left <= 0) return `${block} · passed`;
  const at = new Date((now + left * blockSecs) * 1000);
  const time = at.toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" });
  return `${block} · about ${dateOf(at, now)}, ${time} · in ${blocksSpan(left, blockSecs)}`;
}

/** `at` as a date: `Dec 3`, with its year once it is not `now`'s. */
function dateOf(at: Date, now: number): string {
  const sameYear = at.getFullYear() === new Date(now * 1000).getFullYear();
  return at.toLocaleDateString("en-US", { month: "short", day: "numeric", ...(sameYear ? {} : { year: "numeric" }) });
}

/**
 * The day a timelock's block `height` is expected, for everyone: `Dec 3`, with
 * its year once it is another, as `atBlock` says its date. Null while the `tip`
 * is unknown (0), or once the block is reached (Words.kt `blockDay`).
 */
export function blockDay(height: number, tip: number, blockSecs: number, now: number): string | null {
  const left = height - tip;
  if (tip <= 0 || left <= 0) return null;
  return dateOf(new Date((now + left * blockSecs) * 1000), now);
}

/** What a vault paid for with notes waits for: its coin of `value` sat onchain (Protect.kt `paidWaits`). */
export const paidWaits = (value: number): string => `Paid from your balance: set up once its coin of ${sat(value)} is onchain`;

/** The hours between check-ins for a window of `blocks`, at least one (Safety.kt). */
export const checkInHours = (blocks: number, blockSecs: number): number => Math.max(1, Math.floor((blocks * blockSecs) / 3600));

/** A fee rate in sat/vB: whole, or to a tenth. */
export const feeRate = (rate: number): string => (Number.isInteger(rate) ? `${rate} sat/vB` : `${rate.toFixed(1)} sat/vB`);

/** Two hub addresses are the same hub, a trailing slash aside. */
export const sameHub = (a: string, b: string): boolean => a.replace(/\/+$/, "") === b.replace(/\/+$/, "");

// ---- A vault as a card ----

export interface Cover {
  stands: string;
  on: boolean;
  /** Protecting or being set up. */
  runs: boolean;
  failed: boolean;
  /** Holding what is the person's: protecting, confirming or ending. */
  held: boolean;
  left: string | null;
  ends: string | null;
}

/** The block a contract is to be renewed by: where its terms are not read (0), the block it stops protecting (Words.kt `renewal`). */
export const renewal = (c: Contract): number => (c.renew_by > 0 ? c.renew_by : c.protects_until);

const renewalLine = (c: Contract, height: number, blockSecs: number, now: number): string => {
  const day = blockDay(renewal(c), height, blockSecs, now);
  return day === null ? "Renew now" : `${blocksSpan(renewal(c) - height, blockSecs)} left · renew by ${day}`;
};

const reserveBack = (c: Contract, height: number, blockSecs: number, now: number): string | null => {
  const day = blockDay(c.closes_at, height, blockSecs, now);
  return day === null ? null : `Reserve back around ${day}`;
};

/** `contract` in words at the chain's `height` (0 while unknown). */
export function cover(contract: Contract, height: number, blockSecs = 600, now = Math.floor(Date.now() / 1000)): Cover {
  const type = contract.state.type;
  const on = type === "protecting";
  const runs = on || type === "opening" || type === "confirming";
  const held = on || type === "confirming" || type === "ending";
  const known = height > 0;
  const stands = {
    opening: "Setting up",
    confirming: "Confirming",
    protecting: contract.mock ? "Protecting" : "Live",
    ending: "Ending",
    closed: "Ended",
    failed: "Failed",
  }[type];
  return {
    stands,
    on,
    runs,
    failed: type === "failed",
    held,
    left: !known ? null : on ? renewalLine(contract, height, blockSecs, now) : type === "ending" ? reserveBack(contract, height, blockSecs, now) : null,
    ends: (runs || held) && known ? blocksSpan(contract.closes_at - height, blockSecs) : null,
  };
}

/** Whether `contract` shows outside advanced mode at `now`, seconds since 1970: not once ended, nor failed over a day ago (Words.kt `shown`). */
export function shownContract(contract: Contract, now: number): boolean {
  if (contract.state.type === "closed") return false;
  if (contract.state.type === "failed") return now - contract.created_at < 86_400;
  return true;
}

/** Whether a forced close still has steps to carry on: not done, nor lost (Watch.kt `carriedOn`). */
export const carriedOn = (r: Recovery): boolean => r.stage !== "done" && r.stage !== "lost";

/** The steps of setting a vault up, the last its payment confirming. */
export const SETUP_STEPS = 7;

/** `seconds` as a clock ticks them: `45 s`, `2 min 05 s`. */
export function ticking(seconds: number): string {
  const m = Math.floor(seconds / 60);
  const s = seconds % 60;
  return m === 0 ? `${s} s` : `${m} min ${String(s).padStart(2, "0")} s`;
}

/** The parts of a contract's preparation done and to do, if counted (Words.kt `preparingSays`). */
const partsOf = (step: Extract<OpeningStep, { type: "preparing" }>): { done: number; total: number } | null => {
  const total = step.total ?? 0;
  return total > 0 ? { done: Math.min(step.done ?? 0, total), total } : null;
};

/** What preparing a contract says: how many parts are done when they are counted, else just that it is being prepared: the time left is said once, apart (Words.kt `preparingSays`). */
export function preparingSays(step: Extract<OpeningStep, { type: "preparing" }>): string {
  const parts = partsOf(step);
  if (!parts) return "Preparing the contract";
  return parts.done < parts.total ? `Preparing the contract: ${parts.done} of ${parts.total} parts` : "Preparing the contract: finishing";
}

/** How long the parts done may stand still before preparing is said to be taking longer than usual, in ms. */
export const STALL_MS = 120_000;

/** Where the parts done last grew, as the view saw it: `done` of them at `since` (ms, wall time). */
export interface PreparingWatch {
  done: number;
  since: number;
}

/**
 * What the view has seen of the parts done, given what `step` says at `now`:
 * none unless parts are counted and not all done (nothing to wait on
 * otherwise); started afresh when the count is first seen or changes, up
 * (progress) or down (started again); else as it was. Time is the view's own,
 * for the core says none of it.
 */
export function watchPreparing(watch: PreparingWatch | null, step: OpeningStep | null | undefined, now: number): PreparingWatch | null {
  if (step?.type !== "preparing") return null;
  const parts = partsOf(step);
  if (!parts || parts.done >= parts.total) return null;
  return watch && watch.done === parts.done ? watch : { done: parts.done, since: now };
}

/** Whether preparing is stalled: the parts done stood still for {@link STALL_MS}, with no overall time limit. */
export const preparingStalled = (watch: PreparingWatch | null, now: number): boolean => watch !== null && now - watch.since >= STALL_MS;

export const PREPARING_STALLED = "This is taking longer than usual.";
export const PREPARING_RESTART = "Nothing is lost: it starts the preparation over.";

/** Whether `t` knows how much it sends in all: the hub said, not the core's guess, which is no knowledge (Words.kt `sized`). */
export const sized = (t: Transfer): boolean => t.expected_known;

/** Which of the {@link SETUP_STEPS} `step` is, from 1 (Words.kt `stepNumber`). */
export function stepNumber(step: OpeningStep): number {
  return { terms: 1, preparing: 2, choosing: 3, uploading: 4, signatures: 5, signing: 6, confirming: 7 }[step.type];
}

/** What setting up waits on, in a word or two (Words.kt `setupSays`). */
export function setupSays(step: OpeningStep): string {
  switch (step.type) {
    case "terms":
      return "Asking the hub";
    case "preparing":
      return preparingSays(step);
    case "choosing":
      return "The hub is choosing";
    case "uploading":
      return "Sending to the hub";
    case "signatures":
      return "Waiting for the hub";
    case "signing":
      return "Signing";
    case "confirming":
      return step.confirmations === 0 ? "Waiting for Bitcoin" : "Confirming";
  }
}

/** About how long setting up takes still, from the core's estimate in `seconds`: `About 15 min left`, never 0 while it goes on (Words.kt `timeLeft`). */
export function timeLeft(seconds: number): string {
  return seconds < 60 ? "Less than a minute left" : seconds < 90 * 60 ? `About ${Math.floor((seconds + 30) / 60)} min left` : `About ${Math.floor((seconds + 1800) / 3600)} hours left`;
}

/** Said of a funding that waits on Bitcoin's next block longer than a block takes, in place of a figure (Words.kt `WAITING_FOR_BITCOIN`). */
export const WAITING_FOR_BITCOIN = "Waiting for Bitcoin, any minute";

/** What is said of how long `c`, being set up, takes still: `timeLeft` of the core's estimate, or `WAITING_FOR_BITCOIN` once overdue (Words.kt `timeLeft(c)`). */
export const contractTimeLeft = (c: Contract): string => (c.overdue ? WAITING_FOR_BITCOIN : timeLeft(c.seconds_left ?? 0));

/** How far `c`, being set up, is, from 0 to 1: the core's, by the same estimate as its time left (Words.kt `openingBar`). */
export const openingBar = (c: Contract): number => Math.min(1, Math.max(0, (c.progress ?? 0) / 1000));

const megabytes = (bytes: number): string => `${(bytes / 1_000_000).toFixed(1)} MB`;

/** What setting up sent and got so far, and its speed, for advanced mode and details (Words.kt `transferred`). */
export function transferred(t: Transfer, busy = false): string {
  const parts = [sized(t) ? `${megabytes(t.bytes)} of about ${megabytes(t.expected)}` : `${megabytes(t.bytes)} sent`];
  if (!busy && t.seconds > 0 && t.bytes > 0) {
    const rate = Math.floor(t.bytes / t.seconds);
    parts.push(rate < 100_000 ? `${Math.floor(rate / 1000)} kB/s` : `${megabytes(rate)}/s`);
  }
  return parts.join(" · ");
}

export interface Forcing {
  stands: string;
  says: string | null;
  revocable: boolean;
  failed: boolean;
}

// ---- A forced close's steps ----

/** The title of each step of a recovery's timeline (Android's `stepTitle`, the same words). */
const STEP_TITLES: Record<RecoveryStepKind, string> = {
  claimed: "Claimed",
  request: "Request",
  publication: "Claim filed",
  answer_window: "Hub's time to answer",
  answer: "Hub's answer",
  contest: "Your contest",
  proof: "Hub's proof",
  bad_proof: "Hub's proof does not check",
  challenge: "Your challenge",
  payback: "Payback",
  payout: "Payout",
  sweep: "Back onchain",
  fold: "Closed with the hub",
  lost: "Lost",
};

/** A step's title: the hub's fold reads `Closing with the hub` until `done` (Words.kt `stepTitle`). */
export const stepTitle = (kind: RecoveryStepKind, done = true): string => (kind === "fold" && !done ? "Closing with the hub" : STEP_TITLES[kind]);

/**
 * What a step says under its title, joined by " · ": its amount, `Checks` for
 * a proof done that the recovery proved, what `lost` means, the block it is
 * in once done, or the block it is expected by (or must be by) while not.
 * Empty when it says nothing more (the steps' order and marks are the core's).
 */
export function stepDetail(step: RecoveryStep, height: number, blockSecs: number, now: number, proved = false): string {
  const parts: string[] = [];
  if (step.amount !== null) {
    parts.push(step.kind === "claimed" ? `${sat(step.amount)} out of your balance` : step.kind === "answer" ? `Says ${sat(step.amount)} is owed` : sat(step.amount));
  }
  if (step.kind === "proof" && step.mark === "done" && proved) parts.push("Checks");
  if (step.kind === "lost") parts.push("Its bitcoin went elsewhere");
  if (step.mark === "done") {
    if (step.height !== null) parts.push(`In block ${digits(step.height)}`);
  } else if (step.by !== null) {
    parts.push(atBlock(step.by, height, blockSecs, now));
  }
  return parts.join(" · ");
}

const owed = (r: Recovery): string => (r.corrected !== null ? `The hub says ${sat(r.corrected)} is owed` : "The hub answered");

/** What a contract closed with its hub says while its return is not seen onchain (Words.kt `COMING_BACK`). */
export const COMING_BACK = "Your money is coming back onchain";

/** A forced close in words, at the chain's `height` (Words.kt `forcing`). */
export function forcing(r: Recovery, height: number, blockSecs = 600): Forcing {
  const wait = r.next_at !== null && height > 0 ? blocksSpan(r.next_at - height, blockSecs) : null;
  const revocable = r.stage === "claimed" && !r.irrevocable;
  const [stands, says]: [string, string | null] = (() => {
    switch (r.stage) {
      case "folding":
        return ["Closing with the hub", r.reserve === 0 ? `${COMING_BACK}. If the hub is late, it needs coins of yours onchain to go on` : COMING_BACK];
      case "claimed":
        return ["Forcing closed", wait ? `Final in ${wait}: it can be given up until then` : null];
      case "requesting":
        return ["Requesting", "Asking onchain for what the hub holds"];
      case "requested":
        return ["Requested", wait ? `The hub has ${wait} to answer` : "The hub may answer"];
      case "timing_out":
        return ["Paying back", wait ? `Back onchain in ${wait}` : "The hub did not answer"];
      case "sweeping":
        return ["Sweeping", "To your onchain address, once in a block"];
      case "done":
        return ["Recovered", `${sat(r.received ?? r.claimed)} back onchain`];
      case "answered": {
        const left = r.deadline !== null && height > 0 ? blocksSpan(r.deadline - height, blockSecs) : null;
        return ["Answered", left ? `${owed(r)}: it must prove so within ${left}, or you are paid your claim` : `${owed(r)}: it must prove so, or you are paid your claim`];
      }
      case "lost":
        return ["Lost", "Its bitcoin went elsewhere"];
      case "asserted":
        return ["Hub proved", wait ? `${owed(r)}: paid in ${wait}` : "Being paid"];
      case "challenging":
        return ["Challenging", "The hub's proof does not check: challenging it onchain"];
      case "challenged":
        return ["Challenged", wait ? `The hub has ${wait} to answer the challenge` : "Being paid"];
      case "paid":
        return ["Paying back", wait ? `Back onchain in ${wait}` : "Paid onchain"];
    }
  })();
  return { stands, says, revocable, failed: r.stage === "lost" };
}

// ---- Fees of a forced close ----

/** Whether a contract holds no reserve of hers: its forced close is paid from her own onchain coins alone. Unknown (`null`) is not none. */
export const hasNoReserve = (c: Contract): boolean => c.reserve === 0;

/** Whether any contract still protecting or opening holds no reserve of hers. */
export const anyNoReserve = (contracts: Contract[] | null): boolean => (contracts ?? []).some((c) => isLive(c) && hasNoReserve(c));

/**
 * What to warn of before forcing a vault closed, of its fees as checked (Protect.kt).
 * `reserve` is the contract's own (0: none, its claim is paid from her onchain coins; `null`: not known).
 */
export function forceFeeWarnings(fees: ForceCloseFees | null, elsewhere = 0, reserve: number | null = null): string[] {
  if (!fees) return ["Fees could not be checked now."];
  const out: string[] = [];
  const least = fees.minimum_rate === null ? null : feeRate(fees.minimum_rate);
  const hour = fees.hour_rate === null ? null : feeRate(fees.hour_rate);
  const claim = feeRate(fees.publication_rate);
  const byCheck: Record<FeeCheck, string | null> =
    reserve === 0
      ? {
          insufficient: `Fees are high now: the claim is paid from your onchain coins, at up to ${claim}, below the least the network takes (${least}). It waits for fees to fall or for you to add coins.`,
          tight: `Fees are high now: the claim is paid from your onchain coins, at up to ${claim}, below the ${hour} to confirm within the hour. It may confirm slowly.`,
          unchecked: `Network fees could not be checked now: the claim is paid from your onchain coins, at up to ${claim}.`,
          enough: null,
        }
      : {
          insufficient: `Fees are high now: your reserve pays the claim up to ${claim}, below the least the network takes (${least}). It waits for fees to fall, unless coins of yours onchain add to it.`,
          tight: `Fees are high now: your reserve pays the claim up to ${claim}, below the ${hour} to confirm within the hour. It may confirm slowly, unless coins of yours onchain add to it.`,
          unchecked: `Network fees could not be checked now: your reserve pays the claim up to ${claim}.`,
          enough: null,
        };
  const publication = byCheck[fees.publication];
  if (publication) out.push(publication);
  const challenge = feeRate(fees.challenge_rate);
  if (fees.challenge === "insufficient") out.push(`Should the hub prove falsely, a challenge paid from your largest coin pays up to ${challenge}, below the least the network takes now (${least}).`);
  if (fees.challenge === "tight") out.push(`Should the hub prove falsely, a challenge paid from your largest coin pays up to ${challenge}, below the ${hour} to confirm within the hour now.`);
  if (fees.challenge_shortfall !== null) {
    const without =
      elsewhere >= fees.challenge_shortfall
        ? "Without it, money of yours at other hubs is cashed out for it while you are online, else a challenge pays what your coins hold, and may come too late."
        : "Without it, a challenge pays what your coins hold, and may come too late.";
    out.push(`Keep a coin of at least ${sat(fees.challenge_shortfall)} onchain besides your others first: should the hub prove falsely, your challenge's fee comes from it, set aside until the close is over. ${without}`);
  }
  return out;
}

/** A vault's cost as a share of what it covers: `0.9% of what it covers`. */
export function costShare(cap: number, cost: number): string {
  if (cap <= 0) return "";
  return `${Number(((cost * 100) / cap).toPrecision(2))}% of what it covers`;
}

/** What a vault paid splits into, its reserve (the person's own, if its terms are read) and the cost besides it. */
export function costOf(c: Contract): { cost: number; reserve: number } | null {
  const reserve = c.reserve !== null && c.reserve <= c.price ? c.reserve : null;
  return reserve === null ? null : { cost: c.price - reserve, reserve };
}

// ---- How well a hub's notes are covered ----

export interface HubCover {
  held: number;
  covered: number;
  caps: number;
  notes: number;
  missing: number;
  /** `missing` as said: none while a contract is live and protects something and it is under {@link LEAST_PAYOUT} (Coverage.kt `exposed`). */
  exposed: number;
  room: number;
  /** Something is covered and nothing is said missing: one figure, not "X of Y" (Coverage.kt `protectedAll`). */
  protectedAll: boolean;
  says: string | null;
}

/** What `contracts` protect at `hub` of what `holding` holds there, in whole sat (Coverage.kt `hubCover`). */
export function hubCover(hub: string, holding: Holding | undefined, contracts: Contract[], notes: Notes[]): HubCover {
  const held = holding ? Math.floor((holding.available_msat + holding.pending_msat) / 1000) : 0;
  const protecting = contracts.filter((c) => sameHub(c.hub, hub) && c.state.type === "protecting");
  const covered = Math.min(held, Math.floor(protecting.reduce((n, c) => n + c.covers_msat, 0) / 1000));
  const caps = protecting.reduce((n, c) => n + c.cap, 0);
  return coverOf(held, covered, caps, notes.filter((n) => sameHub(n.hub, hub)).length);
}

/**
 * The button opening a contract at a hub: "Protect" only when something is not protected that a contract could cover
 * (`exposed`, at least the hub's `smallest` contract, any amount if that is not known), else "New contract" (MoneyHub.kt `protectLabel`).
 */
export const protectLabel = (cover: HubCover, smallest: number | null): string =>
  cover.exposed > 0 && cover.exposed >= (smallest ?? 0) ? "Protect" : "New contract";

/** Whether `availableMsat` at a hub reaches {@link LEAST_PAYOUT}, the least a cash-out pays out onchain (MoneyHub.kt `canCashOut`). */
export const canCashOut = (availableMsat: number): boolean => availableMsat >= LEAST_PAYOUT * 1000;

/** Said under a hub's buttons while what it holds is less than a cash-out takes (MoneyHub.kt `CASH_OUT_LEAST`). */
export const CASH_OUT_LEAST = `Cash out takes at least ${LEAST_PAYOUT} sat.`;

/** What "Protected now" says: `held` alone (msat) when all of it counts as protected, else `covered` of it, both to the same decimals (`7,331.000 of 7,331.150 sat`; MoneyHub.kt `protectedNow`). */
export function protectedNow(cover: HubCover, covered: number, held: number): string {
  if (cover.protectedAll) return msat(held);
  const [part, whole] = msatGroup([covered, held]) as [string, string];
  return `${part.replace(/ sat$/, "")} of ${whole}`;
}

/** How much more the live contracts could cover in all, over the hubs `holdings` lists: each hub's room, once (Coverage.kt `liveRoom`). */
export function liveRoom(contracts: Contract[], holdings: Holding[]): number {
  const hubs = [...new Set(contracts.filter((c) => c.state.type === "protecting").map((c) => c.hub.replace(/\/+$/, "")))];
  return hubs.reduce((n, hub) => n + hubCover(hub, holdings.find((h) => sameHub(h.hub, hub)), contracts, []).room, 0);
}

/** Under the grayed balance of a hub whose contract is still opening (MoneyHub.kt `AFTER_OPENING`). */
export const AFTER_OPENING = "After it opens";

/**
 * What the contracts opening put in her balance at a hub, in msat, while nothing is `available` there yet;
 * zero once anything is, or nothing is coming (MoneyHub.kt `incomingMsat`).
 */
export function incomingMsat(contracts: Contract[], available: number): number {
  if (available > 0) return 0;
  return contracts.filter((c) => c.state.type === "opening" && c.funded > 0 && !c.funded_received).reduce((n, c) => n + c.funded * 1000, 0);
}

/** A hub's cover from what is held, covered and capped, in whole sat: what is missing, the room left and how it reads. */
function coverOf(held: number, covered: number, caps: number, notes: number): HubCover {
  const missing = Math.max(0, held - covered);
  const exposed = caps > 0 && covered > 0 && missing < LEAST_PAYOUT ? 0 : missing;
  const room = Math.max(0, caps - covered);
  const says =
    held === 0 && caps === 0
      ? null
      : caps === 0
        ? "Not protected"
        : exposed > 0 && covered === 0
          ? `${sat(exposed)} not protected`
          : exposed > 0
            ? `${digits(covered)} of ${sat(held)} protected, ${sat(exposed)} not`
            : room > 0
              ? `All protected, room for ${sat(room)} more`
              : "All protected, no room for more";
  return { held, covered, caps, notes, missing, exposed, room, protectedAll: covered > 0 && exposed === 0, says };
}

/** What a hub's vaults cover once one of `cap` opens with `funded` of it the person's own. */
export function coverAfter(now: HubCover, cap: number, funded: number): HubCover {
  const held = now.held + funded;
  return coverOf(held, Math.min(held, now.covered + cap), now.caps + cap, now.notes);
}

/** The sub-page of Money for what is held at `hub`; `protect`, to ask what protecting it costs at once (Android's `protectNow`). */
export const heldSub = (hub: string, protect = false): string => `hub:${encodeURIComponent(hub)}${protect ? "#protect" : ""}`;

/** The hub a Money sub-page is of, and whether it asks to protect at once; null if it is not of one. */
export function heldOf(sub: string | undefined): { url: string; protect: boolean } | null {
  if (!sub?.startsWith("hub:")) return null;
  const [url = "", flag] = sub.slice(4).split("#");
  return { url: decodeURIComponent(url), protect: flag === "protect" };
}

/** The least a vault at `hub` protects, if it opens them: its range's least cap, else its one fixed vault's (Coverage.kt `smallestContract`). */
export const smallestContract = (hub: Hub | undefined): number | null => (hub?.contracts ? (hub.contracts.range?.min_cap ?? hub.contracts.cap) : null);

/** Whether to suggest protecting what a hub's vaults leave out: once it reaches the smallest vault, unless dismissed at that much or more. */
export function suggestProtecting(c: HubCover, hub: Hub | undefined, dismissed: number | null): boolean {
  const smallest = smallestContract(hub);
  return smallest !== null && c.exposed >= smallest && (dismissed === null || c.exposed > dismissed);
}

// ---- A vault not opened ----

/** Said of a vault whose funded notes are not in the balance yet: closing waits for them (Format.kt `NOTES_UNRECEIVED`). */
export const NOTES_UNRECEIVED = "Still receiving what you funded this contract with. Try closing it again in a moment.";

/** The core's refusal to close a vault before its funded notes are received (they would be lost): holder/fold.rs. */
const UNRECEIVED = /the notes she funded it with are not received yet/i;

/** Why a vault was not closed, `reason` as the wallet says it: that refusal said as to wait, what to do about it; any other as it was (Format.kt `closeFailure`). */
export const closeFailure = (reason: string): string =>
  UNRECEIVED.test(reason)
    ? NOTES_UNRECEIVED
    : TOO_NEAR_THE_END.test(reason)
      ? CLOSE_TOO_LATE
      : RESTORED_BACKUP.test(reason)
        ? RESTORED_CLOSE_SAYS
        : CLAIM_CHANGED.test(reason)
          ? CLOSE_CHANGED_SAYS
          : reason;

/** Said of a contract restored from a backup, which its close holds until the backup is confirmed the only copy in use (Format.kt `RESTORED_CLOSE_SAYS`). */
export const RESTORED_CLOSE_SAYS =
  "This contract was restored from a backup. Close it only if no other copy closed it with the hub or started closing it. Otherwise use that copy or a newer backup: closing a stale copy can retire notes you received since the backup.";

/** The core's refusal to close a contract restored from a backup not confirmed unused: holder/recovery.rs. */
const RESTORED_BACKUP = /Restored backup:/;

/** Said of a contract too near its end to close with its hub (Format.kt `CLOSE_TOO_LATE`). */
export const CLOSE_TOO_LATE = "This contract is too close to its end to close with the hub. Cash out what you hold there instead.";

/** The core's refusal to close a contract that near its end: holder/fold.rs. */
const TOO_NEAR_THE_END = /too near the end of this contract to close it with the hub/i;

/** What an ending contract says in place of a close, `held` sat being at its hub (Words.kt `endedSays`): nothing can close it early, so what is held is told to be cashed out. */
export const endedSays = (held: number): string =>
  held > 0
    ? "Its protection has ended, so it can't be closed early. What you hold at this hub is not protected: cash out to keep it safe."
    : "Its protection has ended. Your reserve comes back by itself.";

/** Whether the notes a vault was funded with are not in the balance yet: the core's driver records their receipt, and a close before it would lose them (Funding.kt `notesPending`). */
export const notesPending = (c: Contract): boolean => c.funded > 0 && !c.funded_received;

/** The funding guide opened from Send with nothing to send (Home's grayed Send), and what it says then (Funding.kt `NOTHING_TO_SEND`). */
export const FUND_SEND = "fund-send";
export const NOTHING_TO_SEND = "Nothing to send yet. Fund your contract first.";

/** Said of a hub that opens no vault now (Format.kt `HUB_NO_ROOM`). */
export const HUB_NO_ROOM = "This hub can't open new contracts right now. Try later, or use another hub.";

/** The hub's refusals for want of room: its wallet short, its contracts as many as it takes, its openings too many. */
const NO_ROOM = [/the hub's wallet funds [\d,]+ sat of a contract at most now/i, /the hub has [\d,]+ contracts live, its most/i, /too many openings (under way|signed and not funded)/i];

/** Why a protection was not set up, `reason` as the wallet says it: a hub with no room for one said as that, and what to do about it (Format.kt `openFailure`). */
export const openFailure = (reason: string): string => (NO_ROOM.some((r) => r.test(reason)) ? HUB_NO_ROOM : reason);

/** Whether any vault of `contracts` is being opened: the host does it on its own, step by step, and the page asks again while it does. */
export const isOpening = (contracts: Contract[]): boolean => contracts.some((c) => c.state.type === "opening");

/** Whether any vault of `contracts` is set up but not protecting yet (opening, or its F confirming): the host's driver moves it to protecting when F is buried, with no change of the state's revision, so the page asks again while it waits. */
export const isSettingUp = (contracts: Contract[]): boolean => contracts.some((c) => c.state.type === "opening" || c.state.type === "confirming");

// ---- A first vault: where it is paid from, and the funding guide ----

/** Whether a vault protects or is being set up. */
export const isLive = (c: Contract): boolean => ["opening", "confirming", "protecting"].includes(c.state.type);

/** Whether any vault of `contracts` protects or is being set up. */
export const hasVault = (contracts: Contract[]): boolean => contracts.some(isLive);

/** The hub a first vault can be paid for from the balance, with no deposit: the first that opens them, not full, while the notes held cover its reserve and fee. */
export function balanceHub(hubs: Hub[], notesMsat: number): string | null {
  return (
    hubs.find((h) => {
      const t = h.contracts;
      // A hub fixing its terms has no range to price a vault from here (Funding.kt `balanceHub`).
      return t?.range && !t.full && notesMsat > (t.range.reserve + t.range.fee) * 1000;
    })?.url ?? null
  );
}

/** What a first deposit is asked to be, at least, in sat (Funding.kt `FIRST_DEPOSIT`). */
export const FIRST_DEPOSIT = 50_000;

/** Where a first deposit goes, in sat: the hub's opening fee, her reserve held until the contract ends, and the rest to spend; `interest` if the hub takes some on her part (Funding.kt `DepositSplit`). */
export interface DepositSplit {
  fee: number;
  reserve: number;
  spend: number;
  interest: boolean;
}

/** Where a first deposit of `deposit` sat goes at a hub of `range`; null if it pays for no more than the reserve and fee. */
export function depositSplit(deposit: number, range: ContractRange): DepositSplit | null {
  if (deposit <= range.reserve + range.fee) return null;
  return { fee: range.fee, reserve: range.reserve, spend: deposit - range.reserve - range.fee, interest: range.ppm_year_funded > 0 };
}

/** Said under the picture of a deposit when the hub takes interest: it comes off the part to spend, which is drawn without it (Funding.kt `SPLIT_INTEREST`). */
export const SPLIT_INTEREST = "Interest comes off the part to spend now.";

export type FundingStage = "waiting" | "seen" | "in_block" | "opening" | "ready";
const STAGES: FundingStage[] = ["waiting", "seen", "in_block", "opening", "ready"];

/** Where a first funding stands: its vault set up or protecting once there is one, else what is paid on Bitcoin (Funding.kt `stage`). */
export function fundingStage(contracts: Contract[], balance: Balance | null, incoming: number, opening: boolean): FundingStage {
  const vault = [...contracts].sort((a, b) => b.created_at - a.created_at).find(isLive);
  if (vault?.state.type === "protecting") return "ready";
  if (opening || vault) return "opening";
  if (balance && balance.onchain > balance.kept) return "in_block";
  if (incoming > 0) return "seen";
  return "waiting";
}

/** The mark of `step` once the funding is at `at`: done before it, to come after, under way at it (a block and ready are the end). */
export function markOf(step: FundingStage, at: FundingStage): "done" | "now" | "next" {
  const [i, j] = [STAGES.indexOf(step), STAGES.indexOf(at)];
  if (i < j) return "done";
  if (i !== j) return "next";
  return step === "in_block" || step === "ready" ? "done" : "now";
}

/** How long opening a contract is said to take before its own pace says more: the core's first estimate, `FIRST_GUESS` (Protect.kt `SETUP_TAKES`). */
export const SETUP_TAKES = "About 15 min";

/**
 * What a stage says under its title, `coming` sat on their way (Funding.kt
 * `stageSays`). On a `test` network bitcoin is test bitcoin, sent from no
 * exchange; `blockSecs` is what a block takes there.
 */
export function stageSays(stage: FundingStage, coming: number, test = false, blockSecs = 600): string {
  return {
    waiting: test ? "Send test bitcoin to this address." : "Send bitcoin to this address, from any wallet or exchange.",
    seen: `${sat(coming)} on its way. One block is enough, about ${blocksSpan(1, blockSecs)}.`,
    in_block: "Your bitcoin is here. Open your contract to use it in Licash.",
    opening: `This takes ${SETUP_TAKES.charAt(0).toLowerCase()}${SETUP_TAKES.slice(1)}. You can leave the app.`,
    ready: "Protected. Pay and receive in a tap.",
  }[stage];
}

/** Who can pay the onchain address, on a `test` network or not (Receive.kt `senderWords`). */
export const onchainSenders = (test: boolean): string =>
  test ? "Any wallet or faucet that sends test bitcoin onchain." : "Any Bitcoin wallet or exchange that sends onchain.";

/** What the first funding's page is titled at `at`: checking for payments while `behind` Bitcoin with nothing seen (Funding.kt `fundTitle`). */
export function fundTitle(at: FundingStage, behind: boolean, titles: Record<FundingStage, string>): string {
  if (at !== "waiting") return titles[at];
  return behind ? CHECKING : "Fund your contract";
}

/** What the first funding's page says under its title: `stageSays`, but `ALREADY_SENT` while checking for payments (Funding.kt `fundSays`). */
export const fundSays = (at: FundingStage, coming: number, behind: boolean, test: boolean, blockSecs: number): string =>
  at === "waiting" && behind ? ALREADY_SENT : stageSays(at, coming, test, blockSecs);

// ---- Home's next step ----

/** Said on Home's card while the wallet is behind Bitcoin with nothing seen yet (Funding.kt `ALREADY_SENT`). */
export const ALREADY_SENT = "Already sent bitcoin? No need to send it again.";

/** What Home's card and the first funding's page are titled while the wallet is behind Bitcoin with nothing seen yet (Funding.kt `CHECKING`). */
export const CHECKING = "Checking for payments";

export const RENEW_BLOCKS = 2016;

export type Next =
  /** The first funding guided: `coming` once bitcoin is on its way to the address (Funding.kt `setupWords`). */
  | { type: "fund"; coming?: boolean; behind?: boolean }
  | { type: "confirm" }
  /** `roomy`: the live contracts have room to cover it, so it is moved, not given a contract (NextStep.kt `OnBitcoin`). */
  | { type: "onchain"; coin: number; why: NoOffer | null; roomy?: boolean }
  /** A wallet made here, never backed up, holding something (NextStep.kt `Backup`). */
  | { type: "backup" }
  /** A wallet with no recovery words, made before they were 12: to move from. */
  | { type: "wordless" }
  | { type: "renew"; hub: string; blocks: number }
  | { type: "protect"; hub: string; missing: number; first: boolean }
  /** A wallet made here whose words were shown before its birthday was known: `block` to write down with them. */
  | { type: "birthday"; block: number };

/** Whether `next` is shown as a line rather than a card: a warning that asks one thing (NextStep.kt `asRow`). */
export const asRow = (next: Next): boolean => next.type === "backup" || next.type === "wordless";

/** The vault to renew: one protecting that is to be renewed within `within` blocks, at a hub with no other protecting longer nor one being opened (NextStep.kt `renewing`). */
export function renewing(contracts: Contract[], height: number, within = RENEW_BLOCKS): Extract<Next, { type: "renew" }> | null {
  if (height === 0) return null;
  const renewed = (hub: string) =>
    contracts.some((c) => sameHub(c.hub, hub) && (c.state.type === "opening" || c.state.type === "confirming" || (c.state.type === "protecting" && renewal(c) > height + within)));
  const due = contracts
    .filter((c) => c.state.type === "protecting" && c.protects_until > height && renewal(c) <= height + within)
    .filter((c) => !renewed(c.hub))
    .sort((a, b) => renewal(a) - renewal(b))[0];
  return due ? { type: "renew", hub: due.hub, blocks: Math.max(0, renewal(due) - height) } : null;
}

/** What is paid to the wallet on Bitcoin beyond what it keeps on purpose, in sat: 0 if nothing (Words.kt `coinWaiting`). */
export const coinWaiting = (b: Balance): number => Math.max(0, b.onchain - b.kept);

/** Whether the live contracts' `room` covers what waits on Bitcoin whole: then it is moved to Licash, never given a contract (NextStep.kt `roomFor`). */
export const roomFor = (b: Balance, room: number): boolean => coinWaiting(b) > 0 && coinWaiting(b) <= room;

/** What is said of bitcoin onchain that the live contracts have room to cover (NextStep.kt `ROOMY`). */
export const ROOMY = "Open a contract with it to use it in Licash.";

/** What is said of bitcoin onchain that no vault is offered for (NextStep.kt `notOffered`). */
export function notOffered(why: NoOffer | null, name: (hub: string) => string): string {
  if (!why || why.type === "no_coin") return "Open a contract with it to use it in Licash.";
  switch (why.type) {
    case "no_hub":
      return "None of your hubs opens contracts. Try another hub.";
    case "busy":
      return why.closing ? `Your contract at ${name(why.hub)} is still closing. Open a new one once that is over.` : `You have a contract at ${name(why.hub)} already. Try another hub.`;
    case "too_little":
      return "Too little for a contract.";
    case "costly":
      return "A contract would cost more than half of it.";
    case "no_fit":
      return "No contract takes this coin whole. See what each hub offers.";
    case "unanswered":
      return `${name(why.hub)} offers no contract right now. Try later.`;
    case "too_short":
      return "No hub offers a contract long enough to be of use.";
  }
}

/**
 * Home's next step about vaults, the most pressing first: a vault offered
 * for bitcoin that arrived; bitcoin no vault is offered for; a vault to
 * renew; a wallet with no recovery words, to move from (`wordless`); the
 * recovery words of a wallet made here, `backup` while due and
 * something is held; what a hub holds beyond its vaults (`protect`, as {@link suggestProtecting}
 * says). The first funding is guided on the Vaults page, not a step here.
 */
export function vaultStep(input: { contracts: Contract[]; balance: Balance | null; offered: boolean; why: NoOffer | null; height: number; protect: Extract<Next, { type: "protect" }> | null; backup?: boolean; wordless?: boolean; opening?: boolean; room?: number; looking?: boolean }): Next | null {
  const { balance } = input;
  if (!balance) return null;
  const coin = coinWaiting(balance);
  const roomy = roomFor(balance, input.room ?? 0);
  // While a contract opens, the coin paying for it is still onchain, though no contract is offered for it (the opening holds it): Home's "Opening a contract" says it, not a card about it too (Words.kt `waiting`).
  // Nor before the wallet looked for an offer for this coin: a card saying none is offered would be taken back as it arrives (Words.kt `waiting`).
  if (coin > 0 && !input.opening && !input.looking) return input.offered && !roomy ? { type: "confirm" } : { type: "onchain", coin, why: input.why, roomy: roomy || undefined };
  // A vault about to end first, its deadline being what loses money; then backing up a wallet made here that holds something, before what a hub holds is protected.
  return renewing(input.contracts, input.height) ?? (input.wordless ? { type: "wordless" } : input.backup ? { type: "backup" } : input.protect);
}

/**
 * What Home suggests once nothing in {@link vaultStep} is pressing: the
 * birthday to write down (a tap, and money is not at risk while nothing is
 * held, which is when the first funding is guided), then that guide. Never
 * ahead of money at risk, nor of a contract being set up (`opening`).
 */
export function quietStep(input: { fund: boolean; coming?: boolean; behind?: boolean; opening?: boolean; birthday: { due: boolean; block: number | null } }): Next | null {
  const { due, block } = input.birthday;
  if (due && block !== null && block > 0 && !input.opening) return { type: "birthday", block };
  return input.fund ? { type: "fund", coming: input.coming, behind: input.behind } : null;
}

// ---- Exits and consent ----

/** The blocks before a vault ends that a wallet starts to exit it: two weeks of Bitcoin's. */
export const DEFAULT_EXIT_MARGIN = 2016;

const ADDRESS = /^(bc1|tb1|bcrt1)[02-9ac-hj-np-z]{6,87}$|^[mn2][1-9A-HJ-NP-Za-km-z]{25,34}$|^[13][1-9A-HJ-NP-Za-km-z]{25,34}$/i;

/** Why `address` and `margin` are no consent to exit with, or null (the host checks the address against the network). */
export function consentProblem(address: string, margin: string): string | null {
  const a = address.trim();
  const m = margin.trim();
  if (!a) return "Type the address your bitcoin is to come back to.";
  if (!ADDRESS.test(a)) return "That is not a Bitcoin address.";
  if (m !== "" && !/^\d+$/.test(m)) return "The margin is a whole number of blocks.";
  if (m !== "" && Number(m) < 1) return "The margin is at least one block.";
  return null;
}

/** The margin typed, or the default if none. */
export const marginOf = (margin: string): number => (margin.trim() === "" ? DEFAULT_EXIT_MARGIN : Number(margin.trim()));

/** What an exit waits for, in a line. */
export function exitSays(e: ContractExit, height: number, blockSecs: number): string {
  const when = (at: number) => (height > 0 ? blocksSpan(at - height, blockSecs) : null);
  const says: Record<ExitStep, string> = {
    waiting: when(e.cash_at) ? `Starts to close in ${when(e.cash_at)}` : "Waits for its time",
    covered: "Covered: nothing to do",
    needs_consent: `Needs your consent to exit: ${sat(e.uncovered)} of it is not covered`,
    never_fitted: "No exit fits this contract: close it with the hub, or renew it",
    cashing_out: "Cashing out",
    paying: "Paying back onchain",
    folding: "Closing with the hub",
    force_closing: "Forcing closed",
  };
  return says[e.step];
}

/** Whether an exit waits for the person. */
export const exitNeedsYou = (e: ContractExit): boolean => e.step === "needs_consent" || e.step === "never_fitted";

/** What the smallest dispute output is (Protect.kt `OUTPUT_MEANS`). */
export const OUTPUT_MEANS = "A claim through a dispute is paid in outputs of powers of two of this size; less than it is rounded down.";

/**
 * The latest day to come back and act on a contract: its recovery request must
 * be confirmed by then, not just started. The block itself only in advanced
 * mode (Safety.kt `safetyStatus`).
 */
export function safetyStatus(s: ContractSafety, height: number, blockSecs: number, now: number, advanced = false): string {
  if (height <= 0) return "Not known yet";
  if (s.request_by === null) return "Contract too short for your margin";
  if (height > s.request_by) return "Act now";
  return (blockDay(s.request_by, height, blockSecs, now) ?? "Today") + (advanced ? ` · block ${s.request_by}` : "");
}

/** When to close and receive: to be done with the contract and all it holds (Protect.kt `CLOSE_WHEN`). */
export const CLOSE_WHEN = "If you just want to be done with it.";

/** When to cash out first: the contract is then left open, its reserve still hers until it ends (Protect.kt `CASH_OUT_WHEN`). */
export const CASH_OUT_WHEN = "If you are in no hurry: the contract stays open, its reserve still yours.";

/** What closing brings, in a line: `claimed` sat onchain, or her part of the cost alone (Protect.kt `closeGets`). */
export const closeGets = (claimed: number): string => (claimed > 0 ? `You get ${sat(claimed)} onchain, in one transaction.` : "Your part of the contract's cost comes back onchain.");

/** Said when closing first gathers what she holds into one note of exactly the amount, for `feeMsat` (Protect.kt `closeCombines`). */
export const closeCombines = (feeMsat: number): string =>
  `Your wallet first gathers what you hold there into exactly this amount, for a ${msat(feeMsat)} fee to the hub, so the hub cannot trace where it came from or link what you keep there to this close.`;

/** Said of what she holds beyond what closing pays: `keptMsat` stays at `hub` (Protect.kt `closeKeeps`). */
export const closeKeeps = (keptMsat: number, hub: string): string => `${msat(keptMsat)} of what you hold there stays at ${hub}, unprotected. Cash out first to take it too.`;

/** Said of a close signed before: asked again, it pays the same (Protect.kt `CLOSE_SIGNED_SAYS`). */
export const CLOSE_SIGNED_SAYS = "You signed this close already: asked again, it pays the same.";

/** Said while the close's payout is being worked out (Protect.kt `CLOSE_PREVIEWING`). */
export const CLOSE_PREVIEWING = "Working out what closing pays…";

/** Said when what closing pays changed after it was shown (Format.kt `CLOSE_CHANGED_SAYS`). */
export const CLOSE_CHANGED_SAYS = "What closing pays changed while you looked. Check the new amount, then close.";

/** The core's refusal to close for less than what was shown. */
const CLAIM_CHANGED = /what closing pays changed since it was shown: review the close again/i;

/** What closing does, once asked: what the hub pays, what protects no more, when it would end by itself (Protect.kt `closeMeans`). */
export const closeMeans = (hub: string, cap: number, claimed: number, ends: string | null): string =>
  (claimed > 0
    ? `${hub} pays you what you hold there, up to ${sat(cap)}, and your part of the contract's cost comes back with it, in one transaction.`
    : `You hold nothing at ${hub}: closing brings your part of the contract's cost back onchain.`) +
  " It protects nothing from then on." +
  (ends ? ` Otherwise it ends by itself in ${ends}.` : "");

/** How much of a bar `amount` fills, `largest` the longest bar: whole for the largest, a sliver at least while there is any (Protect.kt `splitFraction`). */
export const splitFraction = (amount: number, largest: number): number => (amount === 0 || largest === 0 ? 0 : Math.min(1, Math.max(0.02, amount / largest)));
