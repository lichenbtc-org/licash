// Protection of terms chosen within what a hub allows, worked out (after
// Android's Choose.kt). The numbers of a contract's price, fee, cap and fit
// are the core's, asked of the host (`contract_price`, `contract_fee`,
// `contract_fit`, `contract_cap_at_least`, `contract_max_cap`): the view has
// no copy of that arithmetic. What is here is what Android's Choose.kt does
// in Kotlin on top of them: sizing a contract for what it is for, from a coin
// or one bought, and what it says. Nothing here draws.

import { breakdown, feeParts, type FeeBreakdown } from "./fees";
import { digits, percent, sat, share } from "./format";
import { FIXED_PART } from "./send-logic";
import { coverAfter, type HubCover } from "./vault-logic";
import type { ContractFee, ContractFit, ContractQuote, ContractRange, DepositCoin } from "./types";

// ---- The core's pricing, asked ----

/** A call of the host: `core.call`. */
export type Ask = <T>(method: string, args: Record<string, unknown>) => Promise<T>;

/**
 * `ask`, its answers kept: what the core prices and fits is a function of
 * its arguments, so a slider moved back to where it was asks nothing. Kept
 * up to `most` answers, then begun again.
 */
export function memoized(ask: Ask, most = 500): Ask {
  let kept = new Map<string, Promise<unknown>>();
  return <T,>(method: string, args: Record<string, unknown>) => {
    const key = `${method} ${JSON.stringify(args)}`;
    let answer = kept.get(key);
    if (!answer) {
      if (kept.size >= most) kept = new Map();
      answer = ask<T>(method, args);
      kept.set(key, answer);
      // A failure is not kept: asked again next time.
      answer.catch(() => kept.get(key) === answer && kept.delete(key));
    }
    return answer as Promise<T>;
  };
}

/** The cost of a vault besides its reserve (Fees.kt `ContractFee.cost`). */
export const feeCost = (fee: ContractFee): number => fee.opening + fee.interest + fee.interest_funded;

/** A hub's contracts over some blocks, as the core prices and fits them. */
export interface Terms {
  /** The contract a coin of `coin` sat pays for whole, of `least` sat at least. */
  fit(coin: number, least: number): Promise<ContractFit | null>;
  /** What a cap of `cap` sat costs, `funded` of it hers, the reserve with it. */
  price(cap: number, funded: number): Promise<number>;
  fee(cap: number, funded: number): Promise<ContractFee>;
  /** The smallest cap of `sat` at least. */
  capAtLeast(sat: number): Promise<number | null>;
  /** The largest cap a coin of `coin` sat pays for. */
  maxCap(coin: number): Promise<number | null>;
}

/** The terms of `range` over `blocks`, as `q` quotes them, no inbound asked of the hub. */
export const termsOf = (ask: Ask, q: ContractQuote, range: ContractRange, blocks: number): Terms => ({
  fit: (coin, least) => ask("contract_fit", { range, blocks, coin, least_cap: least, inbound: 0, dust: q.dust, denominations: q.denominations, notes: q.funded_notes }),
  price: (cap, funded) => ask("contract_price", { range, cap, blocks, funded }),
  fee: (cap, funded) => ask("contract_fee", { range, cap, blocks, funded }),
  capAtLeast: (want) => ask("contract_cap_at_least", { range, sat: want }),
  maxCap: (coin) => ask("contract_max_cap", { range, coin }),
});

// ---- What a coin pays, and what it is for ----

/** The coins of `q` a contract within its hub's range takes whole at its suggested length: none if it has no range. */
export async function fitting(ask: Ask, q: ContractQuote): Promise<DepositCoin[]> {
  const range = q.range;
  if (!range) return [];
  const terms = termsOf(ask, q, range, q.suggested_blocks);
  const fits = await Promise.all(q.coins.map((c) => terms.fit(c.value, 0)));
  return q.coins.filter((_, i) => fits[i] !== null);
}

export type IntentId = "PAY" | "BOTH" | "RECEIVE";

/** What protection is for, which sizes it at first: `halves` of what she puts in, in halves, asked of the hub. */
export interface Intent {
  id: IntentId;
  label: string;
  says: string;
  halves: number;
}

export const INTENTS: Intent[] = [
  { id: "PAY", label: "Pay", says: "Only what you put in. It costs the least.", halves: 0 },
  { id: "BOTH", label: "Both", says: "Room for half as much again, to receive too. The hub funds the rest.", halves: 3 },
  { id: "RECEIVE", label: "Receive", says: "Room to receive twice what you put in. The hub funds most of it.", halves: 6 },
];

/** The intent the owner last chose: Pay if none, the hub funding as little as it can. */
export const intentOf = (saved: string | null | undefined): Intent => INTENTS.find((i) => i.id === saved) ?? INTENTS[0]!;

/** The cap asked at least of a coin of `coin` sat, `missing` sat at its hub not protected yet, for `intent`. */
export const intentLeast = (coin: number, missing: number, intent: Intent): number => Math.floor(((coin + missing) * intent.halves) / 2);

/** The contract offered of a coin, `fit` of a least cap, with `least` sat asked: of that cap, else of the largest the hub allows (`most`), else of her part only. */
export const fitFor = async (least: number, most: number, fit: (least: number) => Promise<ContractFit | null>): Promise<ContractFit | null> =>
  (await fit(least)) ?? (await fit(Math.min(least, most))) ?? (await fit(0));

/** The contract offered at first of a coin of `coin` sat, `missing` sat at its hub not protected yet. */
export const intentFit = (coin: number, missing: number, intent: Intent, most: number, fit: (least: number) => Promise<ContractFit | null>): Promise<ContractFit | null> =>
  fitFor(intentLeast(coin, missing, intent), most, fit);

const CAP_STEP = 1_000;

/** The cap asked at `value` of a slider from `low` to `high`: in steps of 1,000 sat but at its ends. */
export function capAt(value: number, low: number, high: number): number {
  if (high <= low) return low;
  const at = Math.min(Math.max(value, low), high);
  return Math.min(Math.max(Math.round(at / CAP_STEP) * CAP_STEP, low), high);
}

/** The blocks at `value` of a slider from `least` to `most`: whole days but at its ends. */
export const DAY_BLOCKS = 144;
export function blocksAt(value: number, least: number, most: number): number {
  const days = Math.max(0, Math.round(value / DAY_BLOCKS)) * DAY_BLOCKS;
  return Math.min(Math.max(days, least), most);
}

// ---- Cashing out first, when no coin pays ----

export interface CashOut {
  cap: number;
  coin: number;
  funded: number;
}

/** What is left at a hub of what a coin cashed out of it takes for the cash-out's own fees: a hundredth and 5,000 sat. */
export const cashOutRoom = (missing: number): number => Math.min(missing, Math.floor(missing / 100) + 5_000);

type Price = (cap: number, funded: number) => Promise<number>;
type Fit = (coin: number, least: number) => Promise<ContractFit | null>;

/**
 * With no coin on Bitcoin that pays for it, the coin to cash out to herself
 * first to protect the `missing` sat not protected yet, of her own: those sat
 * but for the cash-out's fees, the cost and reserve paid from them and the
 * rest her part. At least what the smallest takes, {@link FIXED_PART} hers;
 * at most what the `largest` cap takes, all hers.
 */
export async function cashOutOwn(least: number, largest: number, missing: number, price: Price, fit: Fit): Promise<CashOut | null> {
  if (missing === 0 || largest < least) return null;
  const own = missing - cashOutRoom(missing);
  const low = (await price(least, FIXED_PART)) + FIXED_PART;
  const high = (await price(largest, largest)) + largest;
  if (low > high) return null;
  const coin = Math.min(Math.max(own, low), high);
  const fitted = await fit(coin, least);
  return fitted ? { cap: fitted.cap, coin, funded: fitted.funded } : null;
}

/**
 * The coin to cash out first to protect `missing` sat mostly of the hub's
 * funds: one paying the price of a cap of `asked` sat at least (else the
 * `largest`) and {@link FIXED_PART}, her part. If that cap does not take it
 * whole, the `least`.
 */
export async function cashOutAt(least: number, largest: number, missing: number, price: Price, capAtLeastOf: (sat: number) => Promise<number | null>, asked: number, fit: Fit): Promise<CashOut | null> {
  if (missing === 0 || largest < least) return null;
  const wanted = (await capAtLeastOf(asked)) ?? largest;
  for (const cap of [...new Set([wanted, least])]) {
    const coin = (await price(cap, FIXED_PART)) + FIXED_PART;
    const fitted = await fit(coin, cap);
    if (fitted && fitted.cap === cap) return { cap, coin, funded: fitted.funded };
  }
  return null;
}

// ---- A contract sized ----

/** A contract sized, and the coin paying it whole: `coin` held on Bitcoin, or none for one of `value` sat bought with her balance. */
export interface Sized {
  coin: DepositCoin | null;
  value: number;
  cap: number;
  funded: number;
  low: number;
  high: number;
  bought: boolean;
}

/** What `now` at the hub is once `s` opens: a coin bought out of what is held there, her part back. */
export function after(s: Sized, now: HubCover): HubCover {
  const left = s.bought ? { ...now, held: now.held - Math.min(now.held, s.value) } : now;
  return coverAfter(left, s.cap, s.funded);
}

/**
 * The contract offered, sized the same way whatever pays it, for `intent`
 * unless she `asked` a cover herself. Paid by `coin`, held on Bitcoin, if one
 * fits. Else, if she `buys` one with her balance, the `missing` sat at the hub
 * not protected yet: the coin of {@link cashOutOwn}; or, using `less` of her
 * balance or once that fits none, the coin of {@link cashOutAt}. None if
 * nothing pays one.
 */
export async function sized(terms: Terms, least: number, largest: number, coin: DepositCoin | null, missing: number, buys: boolean, intent: Intent, asked: number | null, less: boolean): Promise<Sized | null> {
  const make = async (c: DepositCoin | null, value: number, own: number, fit: ContractFit): Promise<Sized> => {
    const most = (await terms.maxCap(value)) ?? least;
    return { coin: c, value, cap: fit.cap, funded: fit.funded, low: own, high: Math.max(own, Math.min(most, largest)), bought: c === null };
  };
  if (coin) {
    const own = await terms.fit(coin.value, 0);
    if (!own) return null;
    const most = (await terms.maxCap(coin.value)) ?? least;
    const at = (l: number) => terms.fit(coin.value, l);
    const fit = (asked !== null ? await fitFor(asked, most, at) : null) ?? (await intentFit(coin.value, missing, intent, most, at));
    return fit ? make(coin, coin.value, own.cap, fit) : null;
  }
  if (!buys) return null;
  const wanted = asked ?? intentLeast(0, missing, intent);
  const ownCash = await cashOutOwn(least, largest, missing, terms.price, terms.fit);
  let own: Sized | null = null;
  if (ownCash) {
    const most = (await terms.maxCap(ownCash.coin)) ?? least;
    const fit = await fitFor(wanted, most, (l) => terms.fit(ownCash.coin, l));
    own = fit ? await make(null, ownCash.coin, ownCash.cap, fit) : null;
  }
  if (own && !less) return own;
  const first = await cashOutAt(least, largest, missing, terms.price, terms.capAtLeast, ownCash?.cap ?? wanted, terms.fit);
  if (!first) return null;
  return { coin: null, value: first.coin, cap: first.cap, funded: first.funded, low: least, high: Math.max(least, largest), bought: true };
}

/** What a sheet choosing a contract shows, worked out of what is chosen. */
export interface Plan {
  /** The coins a contract of her part takes whole, the smallest first. */
  payers: DepositCoin[];
  /** The one paying: the one chosen if it still takes one whole, else the smallest. */
  coin: DepositCoin | null;
  s: Sized | null;
  price: number;
  fee: ContractFee | null;
  /** Once paying with her balance was refused: a smaller coin to move out, if the hub lets one. */
  smaller: Sized | null;
}

export interface Chose {
  range: ContractRange;
  coins: DepositCoin[];
  /** The outpoint chosen of the coins, if she chose one. */
  coin: string | null;
  /** The cover she asked herself, past her intent. */
  cap: number | null;
  missing: number;
  buys: boolean;
  intent: Intent;
  less: boolean;
  refused: boolean;
}

/** The contract of what is chosen (Choose.kt `Choosing`, up to what it draws), each number the core's. */
export async function plan(terms: Terms, c: Chose): Promise<Plan> {
  const fits = await Promise.all(c.coins.map((coin) => terms.fit(coin.value, 0)));
  const payers = c.coins.filter((_, i) => fits[i] !== null).sort((a, b) => a.value - b.value);
  const coin = payers.find((p) => p.outpoint === c.coin) ?? payers[0] ?? null;
  const size = (less: boolean) => sized(terms, c.range.min_cap, c.range.max_cap, coin, c.missing, c.buys, c.intent, c.cap, less);
  const s = await size(c.less);
  if (!s) return { payers, coin, s, price: 0, fee: null, smaller: null };
  const [price, fee, smaller] = await Promise.all([terms.price(s.cap, s.funded), terms.fee(s.cap, s.funded), c.refused && s.bought && !c.less ? size(true) : null]);
  return { payers, coin, s, price, fee, smaller };
}

/** Paying for a contract with her balance refused, of a coin of `coin` sat: `why`, said under it while asked of that coin. */
export interface Refused {
  coin: number;
  why: string;
}

// ---- What it says ----

/** Where a coin of `coin` sat paying for protection goes, said under its terms so her balance is not a surprise. */
export function coinSplit(coin: number, cost: number, reserve: number, funded: number): string {
  const spent = cost + reserve + funded;
  const rest = coin > spent ? coin - spent : 0;
  const miners = rest > 0 ? `, and ${sat(rest)} left over pays the network fee` : "";
  return `Your ${sat(coin)}: ${sat(cost)} cost, ${sat(funded)} into your balance to spend, ${sat(reserve)} into it in reserve until the contract ends${miners}. The opening fee is the same at any size, so a larger deposit puts more of it into your balance.`;
}

/** What pays for a contract sized `s` at `hub`, behind its (i): the coin held, or one a swap provider sends for her balance there. */
export function paidWith(s: Sized, hub: string, cost: number, reserve: number): string {
  const split = coinSplit(s.value, cost, reserve, s.funded);
  return s.bought
    ? `A contract is paid with a coin onchain. A swap provider sends one of ${sat(s.value)} to this wallet for your balance at ${hub}, its fee shown before you pay, and the contract opens on it once it confirms. Should it not be, the coin stays yours. ${split}`
    : `One coin you hold onchain, spent whole. ${split}`;
}

/** What protection asks of its owner, said before it is paid for: its end, `ends`, as a day. */
export const duty = (ends: string): string => `Open Licash now and then, and before it ends on ${ends}.`;

/** `seconds` since 1970 as short as `now` lets it be said: the time today, `Yesterday`, `Nov 13`, with its year once it is another. */
export function dayOf(seconds: number, now: number): string {
  const at = new Date(seconds * 1000);
  const today = new Date(now * 1000);
  const start = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const between = Math.round((start(at) - start(today)) / 86_400_000);
  if (between === 0) return at.toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" });
  if (between === -1) return "Yesterday";
  return at.toLocaleDateString("en-US", { month: "short", day: "numeric", ...(at.getFullYear() === today.getFullYear() ? {} : { year: "numeric" }) });
}

const flatFee = (opening: number, cap: number, most: number): string => {
  if (opening === 0 || cap === 0) return "";
  const here = `The opening fee is flat: ${sat(opening)} for any size, ${share(opening, cap)} of this cover`;
  const larger = Math.min(cap * 4, most);
  if (larger <= cap) return `${here}. `;
  return `${here} and ${share(opening, larger)} of one of ${sat(larger)}, so larger covers cost relatively less. `;
};

/** What protection of `cap` sat within `range` costs, itemized as its hub prices it (Fees.kt `contractCost`); in msat as fees are. */
export function contractCost(range: ContractRange, cap: number, fee: ContractFee, funded: number): FeeBreakdown {
  const hubs = cap - Math.min(funded, cap);
  const total = feeCost(fee);
  const parts = feeParts(total * 1000, [
    ["Hub's opening fee", fee.opening * 1000],
    ["Interest on the hub's part", fee.interest * 1000],
    ["Interest on your part", fee.interest_funded * 1000],
  ]);
  const yours = funded === 0 ? "" : ` and ${percent(range.ppm_year_funded)} a year on the ${digits(funded)} sat you fund yourself, paid from your coin and joining your balance once its funding confirms`;
  return breakdown(cap * 1000, total * 1000, {
    components: parts,
    explanation: `${flatFee(fee.opening, cap, range.max_cap)}Interest: ${percent(range.ppm_year)} a year on the ${digits(hubs)} sat the hub funds${yours}. Not in this cost: your reserve, which stays yours and in your balance.`,
    title: "Cost",
    totalLabel: "Total cost",
    amountLabel: "Covers up to",
  });
}

/** How long, at most, her money takes to come back should the hub go silent: usual up to a week, long at two (Safety.kt). */
const DAY_SECONDS = 86_400;
export function exitTint(blocks: number, blockSecs: number): number {
  const seconds = blocks * blockSecs;
  const usual = 7 * DAY_SECONDS;
  const long = 14 * DAY_SECONDS;
  return seconds <= usual ? 0 : seconds >= long ? 1 : (seconds - usual) / (long - usual);
}

/** What she is told of a recovery of `blocks` before opening a contract on it: nothing up to two weeks (Safety.kt). */
export const exitWarning = (blocks: number, blockSecs: number): string | null =>
  blocks * blockSecs <= 14 * DAY_SECONDS
    ? null
    : "This hub gives itself a long time to answer onchain. If it goes silent, your money may take more than two weeks to come back. Choose it if you trust it to stay up, or prefer a hub with shorter windows.";

export const EXIT_MEANS =
  "Should the hub stop answering, your wallet claims your money onchain. Each hub chooses how long it gets to respond and prove its side: longer suits a hub that may be down a while, shorter brings your money back sooner. This is the most it can take, counted from your claim.";
export const OPENS_ONCE_CAUGHT_UP = "The app is still catching up with Bitcoin. Your contract starts opening as soon as it has, and you can cancel until then.";
export const MOCK = "This contract is a test one: it protects nothing.";
export const SETUP_TAKES = "A few minutes, then a confirmation onchain";
export const PROTECTED_AMOUNT = "Protected amount";
export const USE_LESS = "The same contract, moving out only the cost, the reserve and 1,000 sat. The hub funds nearly all of it and charges interest on it, so it costs more.";
export const BOUGHT_BY = "A swap provider turns your balance into the onchain coin that pays for this.";
export const RECEIVE_INSTEAD = "Or receive bitcoin onchain, then protect with it.";
export const NO_COIN = "Paid from bitcoin you hold onchain, and you hold none yet. Receive some onchain, or cash out to yourself, then protect.";
export const NO_FIT = "No contract of this hub takes a coin of yours whole: each is short of the price, or beyond what the largest contract takes.";

// ---- How a vault is opened ----

/** The terms chosen, to open: the cap, the blocks and the coin's outpoint. */
export interface Chosen {
  cap: number;
  blocks: number;
  coin: string;
}

export type Opening =
  | { call: "open_chosen_contract"; args: { hub: string; cap: number; blocks: number; max_price: number; coin: string } }
  | { call: "open_contract"; args: { hub: string; max_price: number } };

/**
 * The call that opens a vault at the hub of `q` for at most `price`: of the
 * terms `chosen` within its range if it has one (Engine.kt `openContract`
 * with a `Chosen`), else of its fixed ones. A hub with a range is never
 * opened plain: that would take its least blocks, whatever the quote shows.
 */
export function openingOf(q: ContractQuote, price: number, chosen: Chosen | null): Opening {
  if (q.range && chosen) return { call: "open_chosen_contract", args: { hub: q.hub, cap: chosen.cap, blocks: chosen.blocks, max_price: price, coin: chosen.coin } };
  return { call: "open_contract", args: { hub: q.hub, max_price: price } };
}

/** The offer's coin, which declining it is kept by (Engine.kt `offeredCoin`). */
export const offeredCoin = (q: ContractQuote): string | null => q.coins[0]?.outpoint ?? null;

/** Whether the offer `q` was declined: its coin's, `declined` the coin last declined. */
export const offerDeclined = (q: ContractQuote | null, declined: string | null): boolean => q !== null && declined !== null && offeredCoin(q) === declined;

// ---- Kept in the view (this browser or webview) ----

export const INTENT_KEY = "licash.intent";
export const DECLINED_KEY = "licash.offer-declined";

/** The part of storage used (as prefs.ts's), so a test can give its own. */
export interface Kept {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

export function readKept(store: Kept | null, key: string): string | null {
  try {
    return store?.getItem(key) ?? null;
  } catch {
    return null;
  }
}

export function writeKept(store: Kept | null, key: string, value: string): void {
  try {
    store?.setItem(key, value);
  } catch {
    // No storage (a private window): it holds until the page is closed.
  }
}
