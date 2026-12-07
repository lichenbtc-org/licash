import { describe, expect, test } from "bun:test";
import { arrivalsSince, arrivedText, comingText, isArrival } from "../src/arrivals";
import { codeName, codeWords, labelOf } from "../src/identities";
import { NOTIFY_KEY, notifyPayment, readNotify, setNotify, type Env } from "../src/notify";
import type { Store } from "../src/prefs";
import type { Activity, ExtraCode } from "../src/types";
import { extraCodes, history } from "./fixtures";

const line = (over: Partial<Activity> & Pick<Activity, "id">): Activity => ({
  ...history[0]!,
  kind: "received",
  state: "done",
  amount_msat: 1_000_000,
  // A received line has no fee, as the core makes it (a bearer note taken excepted).
  fee_msat: 0,
  at: 100,
  ...over,
});

describe("arrivals", () => {
  test("the first look announces nothing, what is there is old", () => {
    const first = arrivalsSince(null, [line({ id: "a" }), line({ id: "b" })], [line({ id: "c", kind: "onchain", state: "pending" })]);
    expect(first.arrived).toEqual([]);
    expect(first.coming).toEqual([]);
    expect(first.seen.size).toBe(3);
  });

  test("a payment that settles after is told once", () => {
    const first = arrivalsSince(null, [line({ id: "a" })], []);
    const second = arrivalsSince(first.seen, [line({ id: "n", at: 200 }), line({ id: "a" })], []);
    expect(second.arrived.map((a) => a.id)).toEqual(["n"]);
    const third = arrivalsSince(second.seen, [line({ id: "n", at: 200 }), line({ id: "a" })], []);
    expect(third.arrived).toEqual([]);
  });

  test("a pending line is told when it settles, not before", () => {
    const first = arrivalsSince(null, [], []);
    const pending = arrivalsSince(first.seen, [line({ id: "p", state: "pending" })], []);
    expect(pending.arrived).toEqual([]);
    const done = arrivalsSince(pending.seen, [line({ id: "p" })], []);
    expect(done.arrived.map((a) => a.id)).toEqual(["p"]);
  });

  test("money out and failures are not arrivals", () => {
    expect(isArrival(line({ id: "s", kind: "sent" }))).toBe(false);
    expect(isArrival(line({ id: "m", kind: "moved" }))).toBe(false);
    expect(isArrival(line({ id: "f", state: "failed" }))).toBe(false);
    expect(isArrival(line({ id: "i", kind: "invoice" }))).toBe(true);
    expect(isArrival(line({ id: "c", kind: "onchain" }))).toBe(true);
  });

  test("several come oldest first, and coins on their way once", () => {
    const first = arrivalsSince(null, [], []);
    const coin = line({ id: "c", kind: "onchain", state: "pending" });
    const next = arrivalsSince(first.seen, [line({ id: "y", at: 300 }), line({ id: "x", at: 200 })], [coin]);
    expect(next.arrived.map((a) => a.id)).toEqual(["x", "y"]);
    expect(next.coming).toEqual([coin]);
    expect(arrivalsSince(next.seen, [], [coin]).coming).toEqual([]);
  });

  test("the words are the amount alone", () => {
    expect(arrivedText([line({ id: "a", amount_msat: 1_000_000 })])).toBe("Received 1,000 sat");
    expect(arrivedText([line({ id: "a", amount_msat: 1_000_000 }), line({ id: "b", amount_msat: 2_000_000 })])).toBe("Received 3,000 sat");
    expect(arrivedText([line({ id: "a", kind: "onchain", amount_msat: 5_000_000 })])).toBe("5,000 sat arrived onchain");
    expect(comingText([line({ id: "a", amount_msat: 5_000_000 })])).toBe("5,000 sat on its way onchain");
    expect(arrivedText([line({ id: "a", memo: "secret", from: "licash1secret" })])).not.toContain("secret");
  });
});

describe("identities", () => {
  const codes: ExtraCode[] = [{ ...extraCodes[0]!, index: 1, label: "Shop", payments: 2 }];
  test("are named, the main one at 0", () => {
    expect(codeName(0, codes)).toBe("Main identity");
    expect(codeName(1, codes)).toBe("Shop");
    expect(codeName(9, codes)).toBe("Identity 9");
  });
  test("say what they took", () => {
    expect(codeWords({ ...codes[0]!, payments: 0 })).toBe("Anonymous, nothing received yet");
    expect(codeWords({ ...codes[0]!, payments: 1 })).toBe("Anonymous, 1 payment received");
    expect(codeWords(codes[0]!)).toBe("Anonymous, 2 payments received");
  });
  test("a typed name is its words, cut", () => {
    expect(labelOf("  my   shop ")).toBe("my shop");
    expect(labelOf("   ")).toBeNull();
    expect(labelOf("x".repeat(80))!.length).toBe(40);
  });
});

describe("notifications", () => {
  const memory = (start: Record<string, string> = {}): Store & { data: Record<string, string> } => {
    const data = { ...start };
    return { data, getItem: (k) => data[k] ?? null, setItem: (k, v) => void (data[k] = v) };
  };
  const shown: string[][] = [];
  const env = (over: Partial<Env> = {}): Env => ({ desktop: null, web: null, hidden: true, ...over });
  const web = (permission: string, asked = "granted") => ({
    permission,
    show: (title: string, body: string) => void shown.push([title, body]),
    ask: async () => asked,
  });
  const desktop = async (title: string, body: string) => void shown.push(["desktop", title, body]);

  test("default on in the desktop app, off on the web, unless chosen", () => {
    expect(readNotify(memory(), env({ desktop }))).toBe(true);
    expect(readNotify(memory(), env({ web: web("default") }))).toBe(false);
    expect(readNotify(memory({ [NOTIFY_KEY]: "0" }), env({ desktop }))).toBe(false);
    expect(readNotify(memory({ [NOTIFY_KEY]: "1" }), env({ web: web("granted") }))).toBe(true);
  });

  test("the web asks for permission when switched on, and stays off if refused", async () => {
    const store = memory();
    expect(await setNotify(true, store, env({ web: web("default", "denied") }))).toBe(false);
    expect(store.data[NOTIFY_KEY]).toBe("0");
    expect(await setNotify(true, store, env({ web: web("default", "granted") }))).toBe(true);
    expect(store.data[NOTIFY_KEY]).toBe("1");
    expect(await setNotify(true, memory(), env())).toBe(false);
  });

  test("the web notifies only while hidden, allowed and on", async () => {
    shown.length = 0;
    const on = memory({ [NOTIFY_KEY]: "1" });
    await notifyPayment("Received 1 sat", on, env({ web: web("granted"), hidden: false }));
    await notifyPayment("Received 1 sat", on, env({ web: web("denied") }));
    await notifyPayment("Received 1 sat", memory(), env({ web: web("granted") }));
    expect(shown).toEqual([]);
    await notifyPayment("Received 1 sat", on, env({ web: web("granted") }));
    expect(shown).toEqual([["Licash", "Received 1 sat"]]);
  });

  test("the desktop leaves the focus to its command, and never throws", async () => {
    shown.length = 0;
    await notifyPayment("Received 1 sat", memory(), env({ desktop, hidden: false }));
    expect(shown).toEqual([["desktop", "Licash", "Received 1 sat"]]);
    await notifyPayment("x", memory(), env({ desktop: async () => Promise.reject(new Error("no")) }));
  });
});
