import { describe, expect, test } from "bun:test";
import { depositFlow, layout, offerFlow, quoteFlow } from "../src/contract-flow";
import { SPLIT_INTEREST } from "../src/vault-logic";

const said = (to: { label: string; amount: number }[]) => to.map((n) => [n.label, n.amount]);

describe("what a contract's money does", () => {
  test("an offer sends a coin to its parts and the hub adds room to receive", () => {
    // The Mutinynet terms: 10,030 of fee and interest, a reserve of 25,000, a coin of 100,000, the hub adding 35,000.
    const flow = offerFlow(100_000, 10_030, 25_000, 64_970, 35_000);
    expect(said(flow.to)).toEqual([["To spend now", 64_970], ["Back when it ends", 25_000], ["Hub fee", 10_030], ["Room to receive", 35_000]]);
    expect(said(flow.from)).toEqual([["You send", 100_000], ["The hub adds", 35_000]]);
    expect(flow.links.filter((l) => l.from === "you").reduce((n, l) => n + l.amount, 0)).toBe(100_000);
    expect(flow.links.filter((l) => l.from === "hub")).toEqual([{ from: "hub", to: "room", amount: 35_000 }]);
    expect(flow.note).toBeUndefined();
  });
  test("parts of nothing are left out and what is left over pays the network", () => {
    const flow = offerFlow(50_000, 10_000, 25_000, 14_700, 0);
    expect(flow.to.map((n) => n.label)).toEqual(["To spend now", "Back when it ends", "Hub fee", "Network fee"]);
    expect(flow.to.at(-1)!.amount).toBe(300);
    expect(flow.from.map((n) => n.label)).toEqual(["You send"]);
    expect(flow.links.reduce((n, l) => n + l.amount, 0)).toBe(50_000);
    expect(offerFlow(50_000, 10_000, 25_000, 15_000, 0).to.some((n) => n.label === "Network fee")).toBe(false);
  });
  test("fixed terms spend the coin whole: the price is her reserve and the hub's fee, the rest hers, the hub adding the rest of the cover", () => {
    const flow = quoteFlow(30_000, 12_000, 100_000, 5_000);
    expect(said(flow.to)).toEqual([["To spend now", 18_000], ["Back when it ends", 5_000], ["Hub fee", 7_000], ["Room to receive", 82_000]]);
    expect(said(flow.from)).toEqual([["You send", 30_000], ["The hub adds", 82_000]]);
    expect(said(quoteFlow(30_000, 12_000, 100_000, 0).to).slice(0, 2)).toEqual([["To spend now", 18_000], ["Hub fee", 12_000]]);
    expect(said(quoteFlow(12_000, 12_000, 0, 20_000).to)).toEqual([["Back when it ends", 12_000]]);
  });
  test("a first deposit draws her side only and says interest comes off what she spends", () => {
    const split = { fee: 10_000, reserve: 25_000, spend: 15_000, interest: false };
    const flow = depositFlow(50_000, split);
    expect(said(flow.from)).toEqual([["You send", 50_000]]);
    expect(said(flow.to)).toEqual([["To spend now", 15_000], ["Back when it ends", 25_000], ["Hub fee", 10_000]]);
    expect(flow.to.some((n) => n.end === "room")).toBe(false);
    expect(flow.note).toBeUndefined();
    expect(depositFlow(50_000, { ...split, interest: true }).note).toBe(SPLIT_INTEREST);
  });
});

describe("where it is drawn", () => {
  test("bars share one scale but none is too thin to see", () => {
    const placed = layout(offerFlow(100_000, 10_030, 25_000, 64_970, 35_000));
    const bar = (end: string) => [...placed.left, ...placed.right].find((p) => p.node.end === end)!.bar;
    expect(bar("you")).toBeCloseTo((120 * 100_000) / 135_000, 2);
    expect((bar("spend") * 100_000) / 64_970).toBeCloseTo(bar("you"), 2);
    const tiny = layout(offerFlow(50_000, 10_000, 25_000, 14_700, 0));
    expect(tiny.right.at(-1)!.bar).toBe(4);
    expect(tiny.right.every((p) => p.height >= 44 && p.barTop >= p.top)).toBe(true);
  });
  test("the shorter column is centered and curves leave and arrive on their bars", () => {
    const placed = layout(depositFlow(50_000, { fee: 10_000, reserve: 25_000, spend: 15_000, interest: false }));
    const you = placed.left[0]!;
    const lowest = placed.right.at(-1)!;
    expect(lowest.top + lowest.height).toBeCloseTo(placed.height, 3);
    expect(you.top).toBeCloseTo((placed.height - you.height) / 2, 3);
    expect(placed.ribbons).toHaveLength(3);
    placed.ribbons.forEach((r, i) => {
      const to = placed.right[i]!;
      expect(r.toY).toBeCloseTo(to.barTop + to.bar / 2, 3);
      expect(r.fromY).toBeGreaterThanOrEqual(you.barTop);
      expect(r.fromY).toBeLessThanOrEqual(you.barTop + you.bar);
    });
    for (let i = 1; i < placed.ribbons.length; i++) {
      const [a, b] = [placed.ribbons[i - 1]!, placed.ribbons[i]!];
      expect(b.fromY - a.fromY).toBeGreaterThanOrEqual((a.width + b.width) / 2 - 0.001);
    }
  });
});
