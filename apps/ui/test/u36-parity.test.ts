// U36: Android's gestures and notices the view lacked (Home.kt swipe up).

import { describe, expect, test } from "bun:test";
import { closingNotices, unseen } from "../src/keep-open-logic";
import { TOLD_MOST, readExitsTold, writeExitsTold } from "../src/prefs";
import { PULL_FIRST, SWIPE_AT, isSwipeUp, type Drag } from "../src/swipe-up";

const memory = () => {
  const m = new Map<string, string>();
  return { getItem: (k: string) => m.get(k) ?? null, setItem: (k: string, v: string) => void m.set(k, v) };
};

const drag = (over: Partial<Drag> = {}): Drag => ({ x: 200, y: 600, lowest: 600, scrolled: 0, ...over });

describe("a swipe up on Home", () => {
  test("far enough, straight up, opens Activity", () => expect(isSwipeUp(drag(), 200, 600 - SWIPE_AT, 0)).toBe(true));
  test("a little short does not", () => expect(isSwipeUp(drag(), 200, 600 - SWIPE_AT + 1, 0)).toBe(false));
  test("down, or sideways more than up, does not", () => {
    expect(isSwipeUp(drag(), 200, 700, 0)).toBe(false);
    expect(isSwipeUp(drag(), 400, 600 - SWIPE_AT, 0)).toBe(false);
    expect(isSwipeUp(drag(), 100, 600 - 80, 0)).toBe(false);
  });
  test("a pull down first is the pull to look, not a swipe", () => {
    expect(isSwipeUp(drag({ lowest: 600 + PULL_FIRST }), 200, 300, 0)).toBe(false);
    expect(isSwipeUp(drag({ lowest: 600 + PULL_FIRST - 1 }), 200, 300, 0)).toBe(true);
  });
  test("a drag that scrolled the page is the page's, not a swipe", () => {
    expect(isSwipeUp(drag({ scrolled: 10 }), 200, 300, 40)).toBe(false);
    // Already at the page's end, what is left over counts.
    expect(isSwipeUp(drag({ scrolled: 40 }), 200, 300, 40)).toBe(true);
  });
});

describe("exit notices told once, across launches", () => {
  const exit = { id: "c1", hub: "https://h", step: "needs_consent", cash_at: 0, force_at: 0, uncovered: 42_000, error: null, owed: 0 } as const;
  test("what is told is added, and not told again", () => {
    const told = new Set<string>();
    const all = closingNotices([exit], [], false);
    expect(unseen(all, told).map((n) => n.key)).toEqual(["exit c1 needs_consent"]);
    expect(unseen(all, told)).toEqual([]);
  });
  test("what was kept by an earlier launch is not told", () => {
    const store = memory();
    writeExitsTold(store, new Set(["exit c1 needs_consent"]));
    expect(unseen(closingNotices([exit], [], false), readExitsTold(store))).toEqual([]);
  });
  test("a step further along is a new notice", () => {
    const told = new Set(["exit c1 needs_consent"]);
    expect(unseen(closingNotices([{ ...exit, step: "force_closing" }], [], false), told).map((n) => n.key)).toEqual(["exit c1 force_closing"]);
  });
  test("nothing kept, or unreadable, is none told: the notice is said once more, never lost", () => {
    expect(readExitsTold(null).size).toBe(0);
    const store = memory();
    store.setItem("licash.exits-told", "not json");
    expect(readExitsTold(store).size).toBe(0);
    store.setItem("licash.exits-told", JSON.stringify(["a", 3, null]));
    expect([...readExitsTold(store)]).toEqual(["a"]);
  });
  test("the newest are kept, a bounded few", () => {
    const store = memory();
    writeExitsTold(store, new Set(Array.from({ length: TOLD_MOST + 20 }, (_, i) => `k${i}`)));
    const kept = readExitsTold(store);
    expect(kept.size).toBe(TOLD_MOST);
    expect(kept.has("k0")).toBe(false);
    expect(kept.has(`k${TOLD_MOST + 19}`)).toBe(true);
  });
});

describe("text drawn in the hairline color, readable in a window", () => {
  test("a fee's share and an empty amount's unit keep Android's color on a phone and take the text's own on a desktop", async () => {
    const css = await Bun.file("src/style.css").text();
    expect(css).toMatch(/\.quiet-part \{\s*color: var\(--outline\);/);
    const desktop = css.slice(css.indexOf("U36: what Android draws in the hairline color"));
    expect(desktop).toContain("@media (min-width: 960px)");
    for (const selector of [".quiet-part", ".amount-row input::placeholder", ".amount-row:has(input:placeholder-shown) .figure-unit"]) expect(desktop).toContain(selector);
    expect(desktop).toContain("color: var(--on-var)");
  });
});
