// U24: the exit margin in days (Prefs.kt `exitMarginDays`, Safety.kt `exitMarginBlocks`).

import { describe, expect, test } from "bun:test";
import { EXIT_MARGIN_DAYS, exitMarginBlocks, exitMarginDays, writeExitMarginDays, type Store } from "../src/prefs";

const memory = (): Store => {
  const items: Record<string, string> = {};
  return { getItem: (k) => items[k] ?? null, setItem: (k, v) => void (items[k] = v) };
};

describe("the exit margin", () => {
  test("about 14 days until set, with no storage too", () => {
    expect(EXIT_MARGIN_DAYS).toBe(14);
    expect(exitMarginDays(memory())).toBe(14);
    expect(exitMarginDays(null)).toBe(14);
  });
  test("kept as set, 1 to 30 days", () => {
    const store = memory();
    writeExitMarginDays(store, 21);
    expect(exitMarginDays(store)).toBe(21);
    writeExitMarginDays(store, 1);
    expect(exitMarginDays(store)).toBe(1);
    writeExitMarginDays(store, 30);
    expect(exitMarginDays(store)).toBe(30);
  });
  test("what is kept out of range or not a number is the usual", () => {
    for (const bad of ["0", "31", "1.5", "-3", "soon", ""]) {
      const store = memory();
      store.setItem("licash.exit-margin-days", bad);
      expect(exitMarginDays(store)).toBe(14);
    }
  });
  test("in blocks, Bitcoin's 144 a day on every network", () => {
    expect(exitMarginBlocks(14)).toBe(2016);
    expect(exitMarginBlocks(1)).toBe(144);
  });
});
