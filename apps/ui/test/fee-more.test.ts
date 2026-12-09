import { describe, expect, test } from "bun:test";
import { feePart, feeSlices } from "../src/breakdown";
import { breakdown, moreLines } from "../src/fees";

// The lines under More add up to the fee, as Fees.kt `moreLines` (FeesTest.kt).
describe("a fee's More lines", () => {
  const terms = { base_msat: 1_000, ppm: 100 };

  test("add up to the total fee: base, rate, notes, then rounding", () => {
    const fee = breakdown(100_000_000, 11_300, { rate: terms, noteMsat: 100 });
    const lines = moreLines(fee)!;
    expect(lines).toEqual([
      ["Base fee", 1_000],
      ["0.01% × 100,000 sat", 10_000],
      ["3 notes × 0.1 sat", 300],
    ]);
    expect(lines.reduce((sum, [, amount]) => sum + amount, 0)).toBe(11_300);
    const more = moreLines({ ...fee, fee: 11_350 })!;
    expect(more[more.length - 1]).toEqual(["Rounding", 50]);
    expect(more.reduce((sum, [, amount]) => sum + amount, 0)).toBe(11_350);
  });

  test("leave out lines of nothing, and say one note as a note", () => {
    expect(moreLines(breakdown(100_000_000, 10_100, { rate: { base_msat: 0, ppm: 100 }, noteMsat: 100 }))).toEqual([
      ["0.01% × 100,000 sat", 10_000],
      ["1 note × 0.1 sat", 100],
    ]);
  });

  test("are hidden when they would not add up", () => {
    expect(moreLines(breakdown(100_000, 50))).toBeNull();
    expect(moreLines(breakdown(100_000, 50, { rate: { base_msat: 1_000, ppm: 0 } }))).toBeNull();
    expect(moreLines(breakdown(100_000, 0, { rate: { base_msat: 0, ppm: 0 } }))).toBeNull();
  });
});

describe("a fee's bar", () => {
  test("gives the hub, a provider and the network each a color of their own", () => {
    const slices = feeSlices([["Hub", 100], ["Swap provider", 50], ["Bitcoin network", 20]], String);
    expect(slices.map((s) => s.part)).toEqual(["hub", "provider", "network"]);
    expect(feePart("Payout provider")).toBe("provider");
    expect(feePart("Hub (estimate)")).toBe("hub");
    expect(feePart("Total fee")).toBe("fee");
  });
});
