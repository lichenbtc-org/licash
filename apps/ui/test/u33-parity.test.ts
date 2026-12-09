// U33: what finished is said as Android says it (Watch.kt), once; vaults signed or not; the end of an
// action felt and said in one place; a screen coming in; haptics through one helper.

import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import type { Core } from "../src/core";
import { PATTERNS, feelConfirm, feelReject, feelToggle } from "../src/feel";
import { depthOf, MOVE_MS, wayOf } from "../src/motion";
import { FELT, saysOf, withOutcomes } from "../src/outcomes";
import { TOLD_MOST, readTold, writeTold } from "../src/prefs";
import { finishedSince, finishedWords, news, settled, stateOf, under, vaultNotices } from "../src/settled";
import { onTold } from "../src/toast";
import type { Activity, Contract } from "../src/types";

const line = (id: string, kind: Activity["kind"], state: Activity["state"], amount_msat = 12_345_000): Activity => ({ id, kind, state, amount_msat, fee_msat: 0, detail: "", at: 1, memo: null, from: null, code: null }) as Activity;

describe("what finished, in Android's words", () => {
  test("done", () => {
    const words = (kind: Activity["kind"]) => finishedWords(line("a", kind, "done"));
    expect(words("sent")).toBe("Sent 12,345 sat");
    expect(words("lightning")).toBe("Paid 12,345 sat over Lightning");
    expect(words("payout")).toBe("Sent 12,345 sat onchain");
    expect(words("sent_onchain")).toBe("Sent 12,345 sat onchain");
    expect(words("swap")).toBe("Moved 12,345 sat between hubs");
    expect(words("moved")).toBe("12,345 sat added to your balance");
    expect(words("invoice")).toBe("Received 12,345 sat over Lightning");
    expect(words("contract")).toBe("Contract ready");
    for (const silent of ["received", "funded", "onchain", "refreshed", "closed"] as const) expect(words(silent)).toBeNull();
  });
  test("failed, with where to read why in sight and none of the why out of it", () => {
    expect(settled(line("a", "sent", "failed"))).toMatchObject({ text: "Sending 12,345 sat failed: see History for why", failed: true });
    expect(settled(line("a", "lightning", "failed"))?.text).toBe("Paying 12,345 sat over Lightning failed: see History for why");
    expect(settled(line("a", "contract", "failed"))?.text).toBe("Opening a contract failed: see History for why");
    expect(news(line("a", "payout", "failed"))).toBe("Sending 12,345 sat onchain failed: open Licash for why");
    expect(news(line("a", "sent", "done"))).toBe("Sent 12,345 sat");
  });
  test("nothing for what is under way, or for what is not told of", () => {
    expect(settled(line("a", "sent", "pending"))).toBeNull();
    expect(settled(line("a", "onchain", "failed"))).toBeNull();
    expect(news(line("a", "received", "done"))).toBeNull();
  });
});

describe("which lines finished since the last look (Watch.kt look)", () => {
  const none = new Set<string>();
  test("none at the first look: what is there is old", () => {
    expect(finishedSince([line("a", "sent", "done")], null, null, none)).toEqual([]);
  });
  test("a line that was under way and is no longer, done or failed", () => {
    const history = [line("a", "sent", "done"), line("b", "lightning", "failed"), line("c", "payout", "pending")];
    const before = under([line("a", "sent", "pending"), line("b", "lightning", "pending"), line("c", "payout", "pending")]);
    expect(finishedSince(history, before, none, none).map((a) => a.id)).toEqual(["a", "b"]);
  });
  test("a line never seen under way is not new, except an invoice paid and taken at once", () => {
    const history = [line("a", "sent", "done"), line("i", "invoice", "done")];
    expect(finishedSince(history, new Set(), new Set(["sent:a"]), none).map((a) => a.id)).toEqual(["i"]);
    expect(finishedSince(history, new Set(), new Set(["sent:a", "invoice:i"]), none)).toEqual([]);
  });
  test("what was told is not told again", () => {
    const history = [line("a", "sent", "done")];
    expect(finishedSince(history, new Set(["sent:a"]), none, new Set(["sent:a"]))).toEqual([]);
  });
});

describe("what was told, kept across a reload", () => {
  const memory = () => {
    const items: Record<string, string> = {};
    return { getItem: (k: string) => items[k] ?? null, setItem: (k: string, v: string) => void (items[k] = v) };
  };
  test("kept and read again; none, or a damaged value, is none", () => {
    const store = memory();
    expect(readTold(store).size).toBe(0);
    writeTold(store, new Set(["sent:a", "vault:x"]));
    expect([...readTold(store)]).toEqual(["sent:a", "vault:x"]);
    store.setItem("licash.told", "{nope");
    expect(readTold(store).size).toBe(0);
    store.setItem("licash.told", JSON.stringify([1, "ok", null]));
    expect([...readTold(store)]).toEqual(["ok"]);
    expect(readTold(null).size).toBe(0);
  });
  test("the newest are kept, not all of time", () => {
    const store = memory();
    writeTold(store, new Set(Array.from({ length: TOLD_MOST + 50 }, (_, i) => `k${i}`)));
    const kept = [...readTold(store)];
    expect(kept).toHaveLength(TOLD_MOST);
    expect(kept.at(-1)).toBe(`k${TOLD_MOST + 49}`);
  });
});

describe("a vault being opened comes to something", () => {
  const vault = (id: string, state: Contract["state"]): Contract => ({ id, hub: "https://hub.example.org", state }) as Contract;
  test("signed: nothing said, it is told once when ready; failed: not opened, a no-room refusal in plain words", () => {
    const before = stateOf([vault("a", { type: "opening" }), vault("b", { type: "opening" })]);
    const told = vaultNotices(before, [vault("a", { type: "confirming" }), vault("b", { type: "failed", reason: "the hub's wallet funds 5,000 sat of a contract at most now" })]);
    expect(told.map((t) => t.text)).toEqual(["Contract not opened. This hub can't open new contracts right now. Try later, or use another hub."]);
    expect(told.map((t) => t.failed)).toEqual([true]);
    expect(vaultNotices(before, [vault("a", { type: "protecting" })])).toEqual([]);
  });
  test("none at the first look, for a state that did not change, or for a vault ending", () => {
    expect(vaultNotices(null, [vault("a", { type: "confirming" })])).toEqual([]);
    expect(vaultNotices(stateOf([vault("a", { type: "opening" })]), [vault("a", { type: "opening" })])).toEqual([]);
    expect(vaultNotices(stateOf([vault("a", { type: "protecting" })]), [vault("a", { type: "ending" })])).toEqual([]);
  });
});

describe("the end of an action", () => {
  let buzzed: number[][];
  let reduced = false;
  const keep = { vibrate: (navigator as unknown as { vibrate?: unknown }).vibrate, matchMedia: (globalThis as { matchMedia?: unknown }).matchMedia };
  beforeEach(() => {
    buzzed = [];
    reduced = false;
    (navigator as unknown as { vibrate: (p: number[]) => boolean }).vibrate = (p) => (buzzed.push(p), true);
    (globalThis as unknown as { matchMedia: () => { matches: boolean } }).matchMedia = () => ({ matches: reduced });
  });
  afterEach(() => {
    (navigator as unknown as { vibrate: unknown }).vibrate = keep.vibrate;
    (globalThis as unknown as { matchMedia: unknown }).matchMedia = keep.matchMedia;
  });
  test("haptics: one helper, a pattern each, none where there is no vibrate or no motion is wanted", () => {
    feelConfirm();
    feelReject();
    feelToggle(true);
    feelToggle(false);
    expect(buzzed).toEqual([[...PATTERNS.confirm], [...PATTERNS.reject], [...PATTERNS.on], [...PATTERNS.off]]);
    reduced = true;
    feelConfirm();
    expect(buzzed).toHaveLength(4);
    reduced = false;
    (navigator as unknown as { vibrate: unknown }).vibrate = undefined;
    expect(() => feelConfirm()).not.toThrow();
  });
  test("a refusing browser is not a failure", () => {
    (navigator as unknown as { vibrate: () => never }).vibrate = () => {
      throw new Error("blocked");
    };
    expect(() => feelReject()).not.toThrow();
  });
  test("nothing is buzzed before the page was ever tapped, where the browser tells", () => {
    const nav = navigator as unknown as { userActivation?: { hasBeenActive: boolean } };
    const had = Object.getOwnPropertyDescriptor(navigator, "userActivation");
    Object.defineProperty(navigator, "userActivation", { value: { hasBeenActive: false }, configurable: true });
    try {
      feelConfirm();
      expect(buzzed).toEqual([]);
      Object.defineProperty(navigator, "userActivation", { value: { hasBeenActive: true }, configurable: true });
      feelConfirm();
      expect(buzzed).toEqual([[...PATTERNS.confirm]]);
    } finally {
      if (had) Object.defineProperty(navigator, "userActivation", had);
      else delete nav.userActivation;
    }
  });
  const core = (answer: (method: string) => Promise<unknown>): Core => ({ kind: "desktop", caps: {} as Core["caps"], call: answer as Core["call"], watch: () => () => {} });
  test("a call Android feels is felt done or failed; others are not", async () => {
    const ok = withOutcomes(core(async () => ({})));
    await ok.call("add_hub", { url: "x" });
    await ok.call("balance");
    expect(buzzed).toEqual([[...PATTERNS.confirm]]);
    const bad = withOutcomes(core(async () => Promise.reject({ kind: "failed", message: "no" })));
    await expect(bad.call("add_hub", { url: "x" })).rejects.toMatchObject({ message: "no" });
    await expect(bad.call("balance")).rejects.toBeDefined();
    expect(buzzed).toEqual([[...PATTERNS.confirm], [...PATTERNS.reject]]);
    expect(FELT.has("close_contract")).toBe(true);
    expect(FELT.has("adopt_bridge")).toBe(true);
    expect(FELT.has("balance")).toBe(false);
  });
  test("a vault closed, forced closed or paid for is said in Android's words, once", async () => {
    const said: string[] = [];
    const stop = onTold((t) => void said.push(t.text));
    await withOutcomes(core(async () => ({}))).call("close_contract", { id: "c" });
    await withOutcomes(core(async () => ({ claimed: 80_000 }))).call("force_close_contract", { id: "c" });
    await withOutcomes(core(async () => ({}))).call("open_paid_contract", { quote: { hub: "https://hub.example.org" } });
    stop();
    expect(said).toEqual([
      "Closed with the hub: your notes and reserve come back onchain once its transaction confirms",
      "Forcing closed: 80,000 sat claimed onchain",
      "Paying for a contract at hub.example.org: it opens once its coin is onchain",
    ]);
    expect(saysOf("add_hub", {}, {})).toBeNull();
  });
  test("a vault closed with the hub says its reserve comes back only if it holds one", async () => {
    const said: string[] = [];
    const stop = onTold((t) => void said.push(t.text));
    const closing = (reserve: number | null) => withOutcomes(core(async (method) => (method === "contracts" ? [{ id: "c", reserve }] : {})));
    await closing(0).call("close_contract", { id: "c" });
    await closing(25_000).call("close_contract", { id: "c" });
    await closing(null).call("close_contract", { id: "c" });
    await closing(0).call("close_contract", { id: "other" });
    stop();
    expect(said).toEqual([
      "Closed with the hub: your notes come back onchain once its transaction confirms",
      "Closed with the hub: your notes and reserve come back onchain once its transaction confirms",
      "Closed with the hub: your notes and reserve come back onchain once its transaction confirms",
      "Closed with the hub: your notes and reserve come back onchain once its transaction confirms",
    ]);
    expect(saysOf("close_contract", {}, {}, 0)).toBe("Closed with the hub: your notes come back onchain once its transaction confirms");
  });
  test("a forced close says when its request must confirm, and warns past the margin, in Android's words", () => {
    const forced = { claimed: 80_000, request_deadline: 10_000, request_blocks_left: 3_000 };
    expect(saysOf("force_close_contract", {}, forced)).toBe("Forcing closed: 80,000 sat claimed onchain. Its request must confirm by block 10000 (3000 blocks left).");
    expect(saysOf("force_close_contract", {}, { ...forced, request_blocks_left: 1, past_safe_margin: true })).toBe(
      "Forcing closed: 80,000 sat claimed onchain. Its request must confirm by block 10000 (1 block left). Past the safe margin: it may not confirm in time; raise the fee if asked.",
    );
  });
  test("a call that failed says nothing over the screen (the sheet has it)", async () => {
    const said: string[] = [];
    const stop = onTold((t) => void said.push(t.text));
    await expect(withOutcomes(core(async () => Promise.reject({ message: "no" }))).call("close_contract", { id: "c" })).rejects.toBeDefined();
    stop();
    expect(said).toEqual([]);
  });
});

describe("a screen coming in (MainActivity.kt moving)", () => {
  test("Home, a page, what a page opens", () => {
    expect(depthOf({ page: "home" })).toBe(0);
    expect(depthOf({ page: "settings" })).toBe(1);
    expect(depthOf({ page: "details", sub: "sent:a" })).toBe(2);
    expect(depthOf({ page: "stats" })).toBe(2);
  });
  test("deeper or the same from the right, back from the left", () => {
    expect(wayOf({ page: "home" }, { page: "settings" })).toBe(1);
    expect(wayOf({ page: "settings" }, { page: "send" })).toBe(1);
    expect(wayOf({ page: "details" }, { page: "activity" })).toBe(-1);
    expect(wayOf({ page: "settings" }, { page: "home" })).toBe(-1);
  });
  test("light: within 200 ms", () => {
    expect(MOVE_MS).toBeLessThanOrEqual(200);
  });
  test("the style says the same, and is off for reduced motion", async () => {
    const css = await Bun.file("src/style.css").text();
    expect(css).toContain("animation: page-in 0.18s ease-out");
    expect(css).toMatch(/@media \(prefers-reduced-motion: reduce\) \{\s*\.stage\[data-moving\] > \.page \{\s*animation: none;/);
  });
});
