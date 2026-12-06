// U36: Android's gestures and notices the view lacked (Home.kt swipe up).

import { describe, expect, test } from "bun:test";
import { PULL_FIRST, SWIPE_AT, isSwipeUp, type Drag } from "../src/swipe-up";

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
