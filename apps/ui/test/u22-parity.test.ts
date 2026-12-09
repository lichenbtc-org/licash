// U22: the tour's easing (Drawings.kt `FastOutSlowInEasing`) and "Not now" on a
// hub's unprotected notes, kept at how much was missing (Prefs.kt `unprotectedDismissed`).

import { describe, expect, test } from "bun:test";
import { readUnprotectedDismissed, writeUnprotectedDismissed, type Store } from "../src/prefs";
import { eased } from "../src/tour-art";
import { suggestProtecting } from "../src/vault-logic";
import type { Hub } from "../src/types";

const memory = (): Store & { items: Record<string, string> } => {
  const items: Record<string, string> = {};
  return { items, getItem: (k) => items[k] ?? null, setItem: (k, v) => void (items[k] = v) };
};

describe("the tour's easing", () => {
  test("starts at none, ends whole, never goes back", () => {
    expect(eased(0)).toBe(0);
    expect(eased(1)).toBe(1);
    expect(eased(-1)).toBe(0);
    expect(eased(2)).toBe(1);
    let before = 0;
    for (let i = 1; i <= 100; i++) {
      const now = eased(i / 100);
      expect(now).toBeGreaterThanOrEqual(before);
      before = now;
    }
  });
  test("fast out, slow in: well past half by half the time", () => {
    expect(eased(0.5)).toBeGreaterThan(0.7);
    expect(eased(0.5)).toBeLessThan(0.9);
    expect(eased(0.1)).toBeLessThan(0.1);
  });
});

describe("Not now on unprotected notes", () => {
  const hub = { contracts: { cap: 100_000, range: null } } as unknown as Hub;
  const cover = (missing: number) => ({ missing, exposed: missing }) as Parameters<typeof suggestProtecting>[0];
  test("nothing is dismissed until it is", () => {
    expect(readUnprotectedDismissed(memory(), "https://hub.example.org")).toBeNull();
    expect(readUnprotectedDismissed(null, "https://hub.example.org")).toBeNull();
  });
  test("kept by hub, a trailing slash the same hub", () => {
    const store = memory();
    writeUnprotectedDismissed(store, "https://hub.example.org/", 150_000);
    expect(readUnprotectedDismissed(store, "https://hub.example.org")).toBe(150_000);
    expect(readUnprotectedDismissed(store, "https://other.example.org")).toBeNull();
  });
  test("zero is a dismissal too", () => {
    const store = memory();
    writeUnprotectedDismissed(store, "https://hub.example.org", 0);
    expect(readUnprotectedDismissed(store, "https://hub.example.org")).toBe(0);
  });
  test("the suggestion stays away until more is missing than when it was dismissed", () => {
    expect(suggestProtecting(cover(150_000), hub, null)).toBe(true);
    expect(suggestProtecting(cover(150_000), hub, 150_000)).toBe(false);
    expect(suggestProtecting(cover(150_001), hub, 150_000)).toBe(true);
  });
});
