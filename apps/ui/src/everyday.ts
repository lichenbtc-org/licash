// What the everyday pages say, worked out from what the wallet answers:
// the history by day, Stats' periods and figures (after Android's
// StatsFigures.kt), the balance's chart, how much is protected (Words.kt)
// and Home's next step (NextStep.kt). Nothing here draws or asks.

import { share } from "./format";
import type { Activity, Balance, BalancePoint, BalanceSample, Kind, StatEvent, Unlink, Way } from "./types";

// ---- The history by day ----

const INCOMING: Kind[] = ["received", "onchain", "invoice", "moved", "funded"];
/** Whether a line paid out, rather than in (Details.kt `paid`). */
export const paidOut = (kind: Kind): boolean => ["sent", "lightning", "payout", "sent_onchain", "contract", "optimized", "bearer", "sent_to_self"].includes(kind);
/** Whether a line costs its fee and pays nothing away: it shows that cost, not an amount (Details.kt `costOnly`). */
export const costOnly = (kind: Kind): boolean => kind === "optimized" || kind === "sent_to_self";
export const isIncoming = (kind: Kind): boolean => INCOMING.includes(kind);

/** The sign before an amount: none for a swap, `−` for what went out. */
export const signOf = (kind: Kind): string => (kind === "swap" ? "" : paidOut(kind) ? "−" : "+");

/** What a line added to the balance: a received line (a bearer note taken) says its face value and its fee, so the balance rose by the one less the other. */
export const netOf = (a: Pick<Activity, "kind" | "amount_msat"> & Partial<Pick<Activity, "fee_msat">>): number => (a.kind === "received" ? Math.max(0, a.amount_msat - (a.fee_msat ?? 0)) : a.amount_msat);

const startOfDay = (seconds: number): number => {
  const d = new Date(seconds * 1000);
  d.setHours(0, 0, 0, 0);
  return d.getTime() / 1000;
};

/** A day as the history heads it: `Today`, `Yesterday`, `Mon, Dec 1`, with the year once not this one. */
export function dayLabel(seconds: number, now: number): string {
  const today = startOfDay(now);
  const day = startOfDay(seconds);
  const between = Math.round((today - day) / 86_400);
  if (between === 0) return "Today";
  if (between === 1) return "Yesterday";
  const date = new Date(seconds * 1000);
  const sameYear = date.getFullYear() === new Date(now * 1000).getFullYear();
  return date.toLocaleDateString("en-US", { weekday: "short", month: "short", day: "numeric", ...(sameYear ? {} : { year: "numeric" }) });
}

/** The time of day of a line, `2:05 PM`. */
export const timeOf = (seconds: number): string => new Date(seconds * 1000).toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" });

/**
 * When `seconds` was, as short as `now` lets it be said: the time today,
 * `Yesterday`, `Nov 13`, and with its year once it is another (Words.kt `day`).
 */
export function day(seconds: number, now: number): string {
  const between = Math.round((startOfDay(now) - startOfDay(seconds)) / 86_400);
  if (between === 0) return timeOf(seconds);
  if (between === 1) return "Yesterday";
  const sameYear = new Date(seconds * 1000).getFullYear() === new Date(now * 1000).getFullYear();
  return new Date(seconds * 1000).toLocaleDateString("en-US", { month: "short", day: "numeric", ...(sameYear ? {} : { year: "numeric" }) });
}

export interface Day<T> {
  label: string;
  items: T[];
}

/**
 * `items` in the order given (newest first), cut into days by when each
 * happened; one with no time goes with the day of the one before it (the
 * first, with Today).
 */
/** The lines of the history to show: those of notes kept in shape (an optimization, a renewal, a payment to oneself) only in advanced mode (History.kt `shown`). */
export const shownHistory = (history: Activity[], advanced: boolean): Activity[] => (advanced ? history : history.filter((a) => a.kind !== "optimized"));

export function groupByDay<T extends { at: number | null }>(items: T[], now: number): Day<T>[] {
  const days: Day<T>[] = [];
  let key: number | null = null;
  for (const item of items) {
    const start: number = item.at === null ? key ?? startOfDay(now) : startOfDay(item.at);
    if (start !== key || !days.length) {
      key = start;
      days.push({ label: dayLabel(start, now), items: [] });
    }
    days[days.length - 1]!.items.push(item);
  }
  return days;
}

/** The key a line of the history is known by, with its kind: ids repeat across kinds. */
export const keyOf = (a: Pick<Activity, "kind" | "id">): string => `${a.kind}:${a.id}`;

// ---- Protection ----

export interface Protection {
  /** In msat. */
  protected: number;
  open: number;
  reserved: number;
  total: number;
}

/**
 * How much of the balance is protected (Words.kt `protection`): its total
 * counts what is on Bitcoin, being added or opening, and the reserves in
 * vaults (Format.kt `Balance.total`); what vaults do not cover of what hubs
 * hold, pending included, is on credit (`Balance.credit`); the rest is protected.
 */
export function protection(b: Balance): Protection {
  const held = b.notes_msat + b.notes_pending_msat;
  const credit = Math.max(0, held - b.covered_msat);
  const total = held + (b.onchain + b.moving + b.opening + b.reserved) * 1000;
  return { protected: total - credit, open: credit, reserved: b.reserved * 1000, total };
}

/** Of the protected, the share that is not reserve, 0 to 1 (a gauge draws the two apart). */
export const ownShare = (p: Protection): number => (p.protected === 0 ? 0 : Math.max(0, p.protected - p.reserved) / p.protected);

/**
 * The least a payout output pays, in sat: Rust's `MIN_REST` (crates/licash-api). What is not protected under it
 * could not be claimed in a dispute, so beside what is protected it is not said unprotected (Words.kt `LEAST_PAYOUT`).
 */
export const LEAST_PAYOUT = 512;

/** What is not protected as said: under {@link LEAST_PAYOUT} beside protected money, none (Words.kt `exposed`). */
export const exposed = (p: Protection): number => (p.protected > 0 && p.open < LEAST_PAYOUT * 1000 ? 0 : p.open);

/** The protected share in whole percent: never 0 with some protected nor 100 with some not. */
export function percent(p: Protection): number {
  const counted = p.protected + exposed(p);
  if (counted === 0) return 0;
  const rounded = Math.round((p.protected * 100) / counted);
  if (p.protected > 0 && rounded === 0) return 1;
  if (exposed(p) > 0 && rounded === 100) return 99;
  return rounded;
}

// ---- Stats: periods ----

export type Period = "day" | "week" | "month" | "year" | "all";
export const PERIODS: { value: Period; word: string }[] = [
  { value: "day", word: "Day" },
  { value: "week", word: "Week" },
  { value: "month", word: "Month" },
  { value: "year", word: "Year" },
  { value: "all", word: "All" },
];

/** A stretch of time in seconds since 1970: from `start`, up to but not with `end`. */
export interface Span {
  start: number;
  end: number;
}
export const EVER: Span = { start: -Infinity, end: Infinity };
const within = (span: Span, at: number) => at >= span.start && at < span.end;

/** The span `back` periods before the one `now` is in (local days, weeks from Monday); All has none before it. */
export function spanOf(period: Period, now: number, back: number): Span {
  if (period === "all") return EVER;
  const today = new Date(startOfDay(now) * 1000);
  let from: Date;
  let to: Date;
  if (period === "day") {
    from = new Date(today.getFullYear(), today.getMonth(), today.getDate() - back);
    to = new Date(from.getFullYear(), from.getMonth(), from.getDate() + 1);
  } else if (period === "week") {
    const sinceMonday = (today.getDay() + 6) % 7;
    from = new Date(today.getFullYear(), today.getMonth(), today.getDate() - sinceMonday - 7 * back);
    to = new Date(from.getFullYear(), from.getMonth(), from.getDate() + 7);
  } else if (period === "month") {
    from = new Date(today.getFullYear(), today.getMonth() - back, 1);
    to = new Date(from.getFullYear(), from.getMonth() + 1, 1);
  } else {
    from = new Date(today.getFullYear() - back, 0, 1);
    to = new Date(from.getFullYear() + 1, 0, 1);
  }
  return { start: from.getTime() / 1000, end: to.getTime() / 1000 };
}

/** What a span is called: `Today`, `Last week`, `October`, `2025`. */
export function periodLabel(period: Period, now: number, back: number): string {
  if (period === "all") return "All time";
  const span = spanOf(period, now, back);
  const first = new Date(span.start * 1000);
  const last = new Date((span.end - 1) * 1000);
  const year = new Date(now * 1000).getFullYear();
  const f = (d: Date, o: Intl.DateTimeFormatOptions) => d.toLocaleDateString("en-US", o);
  if (period === "day") return back === 0 ? "Today" : back === 1 ? "Yesterday" : f(first, { month: "short", day: "numeric", ...(first.getFullYear() === year ? {} : { year: "numeric" }) });
  if (period === "week") {
    if (back === 0) return "This week";
    if (back === 1) return "Last week";
    return first.getMonth() === last.getMonth() ? `${f(first, { month: "short", day: "numeric" })} – ${last.getDate()}` : `${f(first, { month: "short", day: "numeric" })} – ${f(last, { month: "short", day: "numeric" })}`;
  }
  if (period === "month") return back === 0 ? "This month" : back === 1 ? "Last month" : f(first, first.getFullYear() === year ? { month: "long" } : { month: "long", year: "numeric" });
  return back === 0 ? "This year" : back === 1 ? "Last year" : String(first.getFullYear());
}

/**
 * The instants to read the balance at across `span`, up to `now`: the
 * start, then `steps` more spread evenly to the end. A span that began
 * before the first thing that happened (`first`) starts there; so does All.
 */
export function instants(span: Span, now: number, first: number | null, steps = 24): number[] {
  const end = Math.min(span.end, now);
  const start = span === EVER ? first ?? end : first !== null && first > span.start ? first - 1 : span.start;
  if (end <= start) return [Math.floor(end)];
  const all = Array.from({ length: steps + 1 }, (_, i) => Math.floor(start + ((end - start) * i) / steps));
  return all.filter((v, i) => all.indexOf(v) === i);
}

// ---- Stats: figures ----

export interface Tally {
  count: number;
  amount: number;
}

/** What a kind of thing cost: usual (median) and mean, over `count` done. */
export interface Costs {
  count: number;
  usualFee: number;
  meanFee: number;
  usualPpm: number | null;
  meanPpm: number | null;
  usualSecs: number | null;
  meanSecs: number | null;
}

export interface FeeFigures {
  total: number;
  sending: Partial<Record<Way, number>>;
  moving: number;
  upkeep: number;
  protection: number;
  hub: number;
  provider: number;
  network: number;
  unsplit: number;
}

export interface Summary {
  received: Partial<Record<Way, Tally>>;
  sent: Partial<Record<Way, Tally>>;
  failed: number;
  fees: FeeFigures;
  sending: Partial<Record<Way, Costs>>;
  moving: Costs | null;
  swapping: Costs | null;
  optimizing: Costs | null;
  renewing: Costs | null;
  normalizing: Costs | null;
  protecting: Costs | null;
  moved: Tally;
  reshaped: Tally;
  covered: Tally;
  /** How many notes were unlinked, their median and mean wait in seconds. */
  unlinking: { count: number; usual: number; mean: number } | null;
  events: number;
}

export const WAYS: Way[] = ["licash", "lightning", "bitcoin"];
const UPKEEP = ["optimized", "renewed", "normalized"];

export function median(values: number[]): number {
  const sorted = [...values].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  return sorted.length % 2 === 1 ? sorted[mid]! : Math.floor((sorted[mid - 1]! + sorted[mid]!) / 2);
}

const sum = (values: number[]) => values.reduce((a, b) => a + b, 0);

/** What `events`, all done, cost: none if there are none. */
export function costs(events: StatEvent[]): Costs | null {
  if (!events.length) return null;
  const fees = events.map((e) => e.fee_msat);
  const ratios = events.filter((e) => e.amount_msat > 0).map((e) => (e.fee_msat / e.amount_msat) * 1_000_000);
  const times = events.flatMap((e) => (e.took === null ? [] : [e.took]));
  return {
    count: events.length,
    usualFee: median(fees),
    meanFee: Math.floor(sum(fees) / fees.length),
    usualPpm: ratios.length ? Math.floor(medianOf(ratios)) : null,
    meanPpm: ratios.length ? Math.floor(sum(ratios) / ratios.length) : null,
    usualSecs: times.length ? median(times) : null,
    meanSecs: times.length ? Math.floor(sum(times) / times.length) : null,
  };
}

const medianOf = (values: number[]): number => {
  const sorted = [...values].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  return sorted.length % 2 === 1 ? sorted[mid]! : (sorted[mid - 1]! + sorted[mid]!) / 2;
};

/** The settled fees of `events`: the core counts none for what failed or is under way. */
export function feesOf(events: StatEvent[]): FeeFigures {
  const f: FeeFigures = { total: 0, sending: {}, moving: 0, upkeep: 0, protection: 0, hub: 0, provider: 0, network: 0, unsplit: 0 };
  for (const e of events) {
    if (e.fee_msat === 0) continue;
    const told = (e.hub_fee_msat ?? 0) + (e.provider_fee_msat ?? 0) + (e.network_fee_msat ?? 0);
    f.total += e.fee_msat;
    f.hub += e.hub_fee_msat ?? 0;
    f.provider += e.provider_fee_msat ?? 0;
    f.network += e.network_fee_msat ?? 0;
    f.unsplit += e.fee_msat > told ? e.fee_msat - told : 0;
    if (e.flow === "sent") f.sending[e.way] = (f.sending[e.way] ?? 0) + e.fee_msat;
    else if (e.flow === "moved") f.moving += e.fee_msat;
    else if (UPKEEP.includes(e.flow)) f.upkeep += e.fee_msat;
    else if (e.flow === "protection") f.protection += e.fee_msat;
  }
  return f;
}

const tally = (events: StatEvent[]): Tally => ({ count: events.length, amount: sum(events.map((e) => e.amount_msat)) });

/** The figures of `events` and `unlinks` within `span`. */
export function summarize(events: StatEvent[], unlinks: Unlink[], span: Span): Summary {
  const inside = events.filter((e) => (e.at === null ? span === EVER : within(span, e.at)));
  const done = inside.filter((e) => e.state === "done");
  const ways = (flow: string) => {
    const out: Partial<Record<Way, Tally>> = {};
    for (const way of WAYS) {
      const t = tally(done.filter((e) => e.flow === flow && e.way === way));
      if (t.count) out[way] = t;
    }
    return out;
  };
  const of = (flow: string, way?: Way) => costs(done.filter((e) => e.flow === flow && (!way || e.way === way)));
  const moves = done.filter((e) => e.flow === "moved");
  const waited = unlinks.filter((u) => span === EVER || within(span, u.at)).map((u) => u.waited);
  const sending: Partial<Record<Way, Costs>> = {};
  for (const way of WAYS) {
    const c = of("sent", way);
    if (c) sending[way] = c;
  }
  return {
    received: ways("received"),
    sent: ways("sent"),
    failed: inside.filter((e) => e.flow === "sent" && e.state === "failed").length,
    fees: feesOf(inside),
    sending,
    moving: costs(moves.filter((e) => e.way === "bitcoin")),
    swapping: costs(moves.filter((e) => e.way === "licash")),
    optimizing: of("optimized"),
    renewing: of("renewed"),
    normalizing: of("normalized"),
    protecting: of("protection"),
    moved: tally(moves),
    reshaped: tally(done.filter((e) => UPKEEP.includes(e.flow))),
    covered: tally(done.filter((e) => e.flow === "protection")),
    unlinking: waited.length ? { count: waited.length, usual: median(waited), mean: Math.floor(sum(waited) / waited.length) } : null,
    events: inside.length,
  };
}

/** A span of seconds as short as it can be said: `4 s`, `2 min`, `3 h`, `2 days`. */
export function took(seconds: number): string {
  if (seconds < 1) return "under a second";
  if (seconds < 90) return `${seconds} s`;
  if (seconds < 90 * 60) return `${Math.floor((seconds + 30) / 60)} min`;
  if (seconds < 48 * 3600) return `${Math.floor((seconds + 1800) / 3600)} h`;
  return `${Math.floor((seconds + 43_200) / 86_400)} days`;
}

/** A fee's share as parts per million: `0.24%`, null for none. */
export function ppmShare(ppm: number | null): string | null {
  return ppm === null || ppm <= 0 ? null : share(ppm, 1_000_000);
}

/** How long a fee's bar is against the dearest's: at least a sliver, 0.04 to 1. */
export function barOf(ppm: number | null, worst: number): number | null {
  if (ppm === null || worst <= 0) return null;
  return Math.min(1, Math.max(0.04, ppm / worst));
}

export const totalOf = (p: BalancePoint): number => p.licash_msat + p.bitcoin_msat;

/** The change over `points`: none if there is no point. */
export function change(points: BalancePoint[]): { start: number; end: number; up: boolean; by: number } | null {
  if (!points.length) return null;
  const start = totalOf(points[0]!);
  const end = totalOf(points[points.length - 1]!);
  return { start, end, up: end >= start, by: Math.abs(end - start) };
}

// ---- The balance chart ----

/**
 * The balance over time as a line and the area under it, in a `w` by `h`
 * box with `pad` above and below: path data for SVG. A flat balance is a
 * flat line in the middle; fewer than two points draw nothing.
 */
export function chartPaths(values: number[], w: number, h: number, pad = 4): { line: string; area: string } | null {
  if (values.length < 2) return null;
  const lo = Math.min(...values);
  const hi = Math.max(...values);
  const inner = h - 2 * pad;
  const y = (v: number) => (hi === lo ? pad + inner / 2 : pad + inner - ((v - lo) / (hi - lo)) * inner);
  const x = (i: number) => (w * i) / (values.length - 1);
  const r = (n: number) => Math.round(n * 100) / 100;
  const line = values.map((v, i) => `${i ? "L" : "M"}${r(x(i))} ${r(y(v))}`).join(" ");
  return { line, area: `${line} L${r(w)} ${r(h)} L0 ${r(h)} Z` };
}

// ---- Protected on average ----

/** The longest a changed balance is taken to have held with no sample after it: a day and a half. */
export const HOLDS = 36 * 3600;

export interface Averaged {
  protected: number;
  unprotected: number;
  ppm: number;
  recorded: number;
  spanSecs: number;
  since: number;
}

const sameBalance = (a: Balance, b: Balance) => JSON.stringify(a) === JSON.stringify(b);

/**
 * The average protection of `samples`, oldest first, over `span` up to
 * `now`: none if none of it was recorded. A sample holds until the next
 * unless they are further apart than {@link HOLDS} and differ.
 */
export function averaged(samples: BalanceSample[], span: Span, now: number): Averaged | null {
  if (!samples.length) return null;
  const first = samples[0]!.at;
  const from = Math.max(span.start, first);
  const to = Math.min(span.end, now);
  if (to <= from) return null;
  let recorded = 0;
  let protectedSecs = 0;
  let openSecs = 0;
  samples.forEach((a, i) => {
    const next = samples[i + 1];
    let until: number | null = null;
    if (next && (next.at - a.at <= HOLDS || sameBalance(a.balance, next.balance))) until = next.at;
    else if (!next && now - a.at <= HOLDS) until = now;
    if (until === null) return;
    const begin = Math.max(a.at, from);
    const end = Math.min(until, to);
    if (end <= begin) return;
    const p = protection(a.balance);
    recorded += end - begin;
    protectedSecs += p.protected * (end - begin);
    openSecs += p.open * (end - begin);
  });
  if (recorded === 0) return null;
  const all = protectedSecs + openSecs;
  return {
    protected: Math.floor(protectedSecs / recorded),
    unprotected: Math.floor(openSecs / recorded),
    ppm: all === 0 ? 0 : Math.floor((protectedSecs / all) * 1_000_000),
    recorded,
    spanSecs: to - (span.start === -Infinity ? from : span.start),
    since: first,
  };
}

// ---- Home's next step ----

/** The one thing Home suggests next, as far as the host tells (NextStep.kt). */
export type Next = { type: "onchain"; coin: number };

/**
 * The next step of what the host tells: bitcoin held onchain, not in the
 * balance yet. The steps about vaults (fund, confirm, renew, protect) need
 * the vault flows and what the host says of its offers: not here yet.
 */
export function nextStep(b: Balance | null): Next | null {
  if (!b) return null;
  return b.onchain > 0 ? { type: "onchain", coin: b.onchain } : null;
}
