// Asking once to tell of payments out of sight (notify-ask.tsx; MainActivity.kt asks once there is a wallet).

import { describe, expect, test } from "bun:test";
import { shouldAsk } from "../src/notify-ask";
import { readNotifyAsked, writeNotifyAsked } from "../src/prefs";

const memory = () => {
  const m = new Map<string, string>();
  return { getItem: (k: string) => m.get(k) ?? null, setItem: (k: string, v: string) => void m.set(k, v) };
};

describe("when to ask", () => {
  test("on the web, undecided, never asked", () => expect(shouldAsk({ permission: "default" }, false, true)).toBe(true));
  test("not once asked", () => expect(shouldAsk({ permission: "default" }, true, true)).toBe(false));
  test("not where the browser decided", () => {
    expect(shouldAsk({ permission: "granted" }, false, true)).toBe(false);
    expect(shouldAsk({ permission: "denied" }, false, true)).toBe(false);
  });
  test("not where there are no notifications", () => expect(shouldAsk({ permission: null }, false, true)).toBe(false));
  test("not off the web (the desktop needs no permission)", () => expect(shouldAsk({ permission: "default" }, false, false)).toBe(false));
});

describe("kept as asked", () => {
  test("absent is not asked, written is", () => {
    const s = memory();
    expect(readNotifyAsked(s)).toBe(false);
    writeNotifyAsked(s);
    expect(readNotifyAsked(s)).toBe(true);
  });
  test("no storage: not asked, nothing thrown", () => {
    expect(readNotifyAsked(null)).toBe(false);
    expect(() => writeNotifyAsked(null)).not.toThrow();
  });
});
