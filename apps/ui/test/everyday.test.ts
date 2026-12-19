import { describe, expect, test } from "bun:test";
import { averaged, barOf, change, chartPaths, costOnly, costs, day,  instants, median, nextStep, paidOut, paymentFees, percent, periodLabel, protection, shownHistory, signOf, spanOf, summarize, took } from "../src/everyday";
import { titleOf } from "../src/activity";
import { balance, history, stats } from "./fixtures";
import type { Activity, StatEvent } from "../src/types";

/** A local time as seconds since 1970 (the groupings are by the local day). */
const local = (y: number, m: number, d: number, h = 12) => new Date(y, m - 1, d, h).getTime() / 1000;
const NOW = local(2026, 12, 5);

describe("a line's day, as Android says it", () => {
  test("the time today, Yesterday, the date this year, the date with its year once another", () => {
    expect(day(local(2026, 12, 5, 8), NOW)).toBe(new Date(local(2026, 12, 5, 8) * 1000).toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" }));
    expect(day(local(2026, 12, 4, 23), NOW)).toBe("Yesterday");
    expect(day(local(2026, 12, 3), NOW)).toBe("Dec 3");
    expect(day(local(2026, 11, 20), NOW)).toBe("Nov 20");
    expect(day(local(2025, 11, 20), NOW)).toBe("Nov 20, 2025");
  });
});

describe("the history's lines", () => {
  test("signs: out is minus, a swap none", () => {
    expect([signOf("sent"), signOf("received"), signOf("swap"), signOf("refreshed")]).toEqual(["−", "+", "", "−"]);
    // A bearer note made leaves the wallet; what comes back is a receipt.
    expect(signOf("bearer")).toBe("−");
    expect(signOf("sent_to_self")).toBe("−");
  });
});

describe("stats periods", () => {
  test("a month is its first day to the next month's", () => {
    const s = spanOf("month", NOW, 0);
    expect(new Date(s.start * 1000).getDate()).toBe(1);
    expect(new Date(s.start * 1000).getMonth()).toBe(11);
    expect(new Date(s.end * 1000).getFullYear()).toBe(2027);
    expect(spanOf("month", NOW, 12).start).toBe(local(2025, 12, 1, 0));
  });

  test("a week starts on Monday", () => {
    // 2026-12-05 is a Saturday.
    expect(new Date(spanOf("week", NOW, 0).start * 1000).getDay()).toBe(1);
    expect(new Date(spanOf("week", NOW, 0).start * 1000).getDate()).toBe(30);
  });

  test("labels", () => {
    expect(periodLabel("day", NOW, 0)).toBe("Today");
    expect(periodLabel("month", NOW, 1)).toBe("Last month");
    expect(periodLabel("month", NOW, 2)).toBe("October");
    expect(periodLabel("year", NOW, 2)).toBe("2024");
    expect(periodLabel("all", NOW, 0)).toBe("All time");
  });

  test("instants: the start and 24 more, from the first event when later; one when empty", () => {
    const span = spanOf("month", NOW, 0);
    const at = instants(span, NOW, null);
    expect(at.length).toBe(25);
    expect(at[0]).toBe(span.start);
    expect(at[24]).toBe(NOW);
    expect(instants(span, NOW, span.start + 1000)[0]).toBe(span.start + 999);
    expect(instants(spanOf("all", NOW, 0), NOW, null)).toEqual([NOW]);
  });
});

describe("stats figures", () => {
  const event = (e: Partial<StatEvent>): StatEvent => ({ ...stats.events[0]!, id: "x", flow: "sent", way: "licash", state: "done", at: NOW - 100, took: null, amount_msat: 1_000_000, fee_msat: 1000, hub_fee_msat: null, provider_fee_msat: null, network_fee_msat: null, ...e });

  test("median and costs", () => {
    expect(median([5, 1, 3])).toBe(3);
    expect(median([1, 2, 3, 10])).toBe(2);
    const c = costs([event({ fee_msat: 1000, took: 2 }), event({ fee_msat: 3000, took: 4 }), event({ fee_msat: 2000 })])!;
    expect([c.count, c.usualFee, c.meanFee, c.usualPpm, c.usualSecs, c.meanSecs]).toEqual([3, 2000, 2000, 2000, 3, 3]);
    expect(costs([])).toBeNull();
  });

  test("summarize counts done events in the span, fees once paid, a failed send apart", () => {
    const events = [
      event({ id: "1" }),
      event({ id: "2", way: "lightning", fee_msat: 5000, hub_fee_msat: 2000, network_fee_msat: 1000 }),
      event({ id: "3", state: "failed", fee_msat: 0 }),
      event({ id: "4", state: "pending", fee_msat: 0 }),
      event({ id: "5", flow: "received", amount_msat: 7_000_000, fee_msat: 0 }),
      event({ id: "6", at: NOW - 400 * 86_400 }),
    ];
    const s = summarize(events, spanOf("month", NOW, 0));
    expect(s.events).toBe(5);
    expect(s.sent.licash).toEqual({ count: 1, amount: 1_000_000 });
    expect(s.sent.lightning?.count).toBe(1);
    expect(s.received.licash).toEqual({ count: 1, amount: 7_000_000 });
    expect(s.failed).toBe(1);
    expect(s.fees.total).toBe(6000);
    expect(s.fees.hub).toBe(2000);
    expect(s.fees.unsplit).toBe(1000 + (5000 - 3000));
    expect(s.fees.sending).toEqual({ licash: 1000, lightning: 5000 });
    expect(paymentFees(s.fees)).toBe(6000);
    expect(summarize(events, spanOf("all", NOW, 0)).events).toBe(6);
  });

  test("a hub backup's cost is a line of upkeep of its own, apart from a refresh", () => {
    const events = [event({ id: "1", flow: "refreshed", fee_msat: 300 }), event({ id: "2", flow: "hub_backup", amount_msat: 0, fee_msat: 3100 })];
    const f = summarize(events, spanOf("month", NOW, 0)).fees;
    expect(f.total).toBe(3400);
    expect(f.upkeep).toBe(300);
    expect(f.backups).toBe(3100);
    expect(paymentFees(f)).toBe(0);
  });

  test("what sending cost leaves out moving, upkeep and contracts", () => {
    const events = [
      event({ id: "1", fee_msat: 1000 }),
      event({ id: "2", flow: "moved", fee_msat: 500 }),
      event({ id: "3", flow: "refreshed", fee_msat: 300 }),
      event({ id: "4", flow: "protection", way: "bitcoin", amount_msat: 10_000_000, fee_msat: 20_000_000 }),
    ];
    const f = summarize(events, spanOf("month", NOW, 0)).fees;
    expect(f.total).toBe(20_001_800);
    expect(f.backups).toBe(0);
    expect(f.protection).toBe(20_000_000);
    expect(paymentFees(f)).toBe(1000);
  });

  test("the fixture's events summarize without throwing", () => {
    expect(summarize(stats.events, spanOf("all", NOW, 0)).events).toBe(stats.events.length);
  });

  test("took reads short", () => {
    expect([took(0), took(4), took(120), took(7200), took(5 * 86_400)]).toEqual(["under a second", "4 s", "2 min", "2 h", "5 days"]);
  });

  test("a cost bar is at least a sliver, at most whole", () => {
    expect(barOf(500, 1000)).toBe(0.5);
    expect(barOf(1, 1000)).toBe(0.04);
    expect(barOf(null, 1000)).toBeNull();
  });
});

describe("the balance chart", () => {
  test("scales to the box: the lowest at the bottom, the highest at the top", () => {
    const { line, area } = chartPaths([0, 50, 100], 200, 100, 4)!;
    expect(line).toBe("M0 96 L100 50 L200 4");
    expect(area).toBe("M0 96 L100 50 L200 4 L200 100 L0 100 Z");
  });
  test("a flat balance is a line in the middle; fewer than two points draw nothing", () => {
    expect(chartPaths([7, 7], 100, 100, 0)!.line).toBe("M0 50 L100 50");
    expect(chartPaths([7], 100, 100)).toBeNull();
  });
  test("change", () => {
    const p = (n: number) => ({ at: 0, licash_msat: n, bitcoin_msat: 1000, hubs: [] });
    expect(change([p(1000), p(5000)])).toEqual({ start: 2000, end: 6000, up: true, by: 4000 });
    expect(change([])).toBeNull();
  });
});

describe("protection", () => {
  test("what vaults cover is protected, the rest and what is pending is on credit", () => {
    const p = protection({ ...balance, notes_msat: 10_000_000, covered_msat: 4_000_000, notes_pending_msat: 1_000_000, onchain: 5, moving: 0, opening: 3, reserved: 2 });
    // Format.kt `Balance.total`: what is on Bitcoin, being added or opening, and the reserves in vaults, in all.
    expect(p.total).toBe(10_000_000 + 1_000_000 + (5 + 3 + 2) * 1000);
    expect(p.open).toBe(7_000_000);
    expect(p.protected).toBe(4_010_000);
    expect(p.reserved).toBe(2000);
  });
  test("never 0% with some protected nor 100% with some not", () => {
    expect(percent({ protected: 1, open: 10_000_000, reserved: 0, total: 10_000_001 })).toBe(1);
    expect(percent({ protected: 1_000_000_000, open: 600_000, reserved: 0, total: 1_000_600_000 })).toBe(99);
    // Under the least payout (512 sat) beside protected money: not said.
    expect(percent({ protected: 10_000_000, open: 5000, reserved: 0, total: 10_005_000 })).toBe(100);
    expect(percent({ protected: 10_000_000, open: 999, reserved: 0, total: 10_000_999 })).toBe(100);
  });
  test("averaged: samples hold until the next; a gap with a change is not counted", () => {
    const sample = (at: number, covered: number) => ({ at, balance: { ...balance, notes_msat: 1_000_000, covered_msat: covered, notes_pending_msat: 0, onchain: 0, moving: 0 } });
    const span = { start: 0, end: 1000 };
    const a = averaged([sample(0, 1_000_000), sample(500, 0)], span, 1000)!;
    expect(a.recorded).toBe(1000);
    expect(a.ppm).toBe(500_000);
    expect(averaged([], span, 1000)).toBeNull();
    const gap = averaged([sample(0, 1_000_000), sample(200_000, 0)], { start: 0, end: 300_000 }, 300_000)!;
    expect(gap.recorded).toBe(100_000);
  });
});

describe("home's next step", () => {
  test("bitcoin onchain is the step; nothing when none", () => {
    expect(nextStep({ ...balance, onchain: 50_000 })).toEqual({ type: "onchain", coin: 50_000 });
    expect(nextStep({ ...balance, onchain: 0 })).toBeNull();
    expect(nextStep(null)).toBeNull();
  });
});

describe("the lines of a hub backup", () => {
  const lines: Activity[] = [{ ...history[0]!, kind: "sent" }, { ...history[0]!, kind: "hub_backup", id: "b" }];

  test("are shown in every mode, named, and cost only", () => {
    expect(shownHistory(lines, false)).toEqual(lines);
    expect(shownHistory(lines, true)).toEqual(lines);
    expect(titleOf({ kind: "hub_backup" })).toBe("Hub backup");
    expect(costOnly("hub_backup")).toBe(true);
    expect(paidOut("hub_backup")).toBe(true);
    expect(signOf("hub_backup")).toBe(signOf("refreshed"));
  });
});

describe("the lines of notes refreshed", () => {
  const lines: Activity[] = [{ ...history[0]!, kind: "sent" }, { ...history[0]!, kind: "refreshed", id: "o" }];

  test("are shown in advanced mode only, named as Android names them", () => {
    expect(shownHistory(lines, false).map((a) => a.kind)).toEqual(["sent"]);
    expect(shownHistory(lines, true)).toEqual(lines);
    expect(titleOf({ kind: "refreshed" })).toBe("Refreshing your balance");
    // An amount paid to oneself was asked for: always shown, and told apart from the refresh.
    const self: Activity[] = [...lines, { ...history[0]!, kind: "sent_to_self", id: "s" }];
    expect(shownHistory(self, false).map((a) => a.kind)).toEqual(["sent", "sent_to_self"]);
    expect(titleOf({ kind: "sent_to_self" })).toBe("Paid to yourself");
    expect(costOnly("sent_to_self") && costOnly("refreshed") && !costOnly("sent")).toBe(true);
    // Her part of a contract's coin has no line of its own: the old one is said plainly.
    expect(titleOf({ kind: "funded" })).toBe("From onchain");
  });
});
