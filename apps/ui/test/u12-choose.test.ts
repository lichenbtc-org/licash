// U12: a vault is opened as Android opens it (Choose.kt, MoneyHub.kt, Engine.kt
// `openContract`). The core's pricing is asked of the host (`contract_price` and
// the rest; their answers are tested in apps/desktop/host/tests/view.rs against
// the core's own cases), so here a stand-in answers them and what is tested is
// what the view does with the answers: Choose.kt's sizing, case by case, which
// calls it makes with which arguments, and what a vault is opened with.

import { describe, expect, test } from "bun:test";
import {
  INTENTS,
  after,
  blocksAt,
  blocksPerDay,
  capAt,
  cashOutAt,
  cashOutOwn,
  cashOutRoom,
  dayOf,
  duty,
  exitTint,
  exitWarning,
  fitFor,
  fitting,
  intentFit,
  intentLeast,
  intentOf,
  intentSays,
  memoized,
  NO_COIN,
  offerDeclined,
  offeredCoin,
  openingOf,
  plan,
  sized,
  termsOf,
  type Ask,
  type Terms,
} from "../src/choose-logic";
import { coinSlices, feeSlices } from "../src/breakdown";
import { hubCover, heldOf, heldSub } from "../src/vault-logic";
import type { ContractQuote, ContractRange } from "../src/types";
import { contractQuote } from "./fixtures";

const range: ContractRange = {
  min_cap: 131_071,
  max_cap: 67_108_863,
  min_blocks: 4_032,
  max_blocks: 100_000,
  per_coin: 4_294_967_295,
  reserve: 2_000,
  fee: 3_000,
  ppm_year: 10_000,
  ppm_year_funded: 0,
  year_blocks: 52_560,
};
const coin = { outpoint: "a:0", value: 300_000 };
const quote = (over: Partial<ContractQuote> = {}): ContractQuote => ({ ...contractQuote, range, dust: 330, denominations: [1, 2, 4], funded_notes: 32, suggested_blocks: 26_280, coins: [coin], ...over });

/** What the host answers, simply: a flat price, the cap asked or the least, all of a coin beyond its price her part. Not the core's (view.rs has that). */
const PRICE = 5_000;
const stub: Terms = {
  price: async () => PRICE,
  fee: async () => ({ opening: 3_000, interest: 0, interest_funded: 0 }),
  capAtLeast: async (sat) => (sat > range.max_cap ? null : Math.max(sat, range.min_cap)),
  maxCap: async (c) => (c * 20 < range.min_cap ? null : Math.min(c * 20, range.max_cap)),
  fit: async (c, least) => (c <= PRICE ? null : { cap: Math.max(least, c - PRICE, range.min_cap), funded: c - PRICE }),
};

describe("the core's pricing is asked of the host, as named there", () => {
  test("each number is a call with the core's arguments", async () => {
    const calls: [string, Record<string, unknown>][] = [];
    const ask: Ask = async <T,>(method: string, args: Record<string, unknown>) => {
      calls.push([method, args]);
      return null as T;
    };
    const q = quote({ denominations: [1, 2], funded_notes: 7, dust: 330 });
    const t = termsOf(ask, q, range, 5_000);
    await t.fit(70_000, 131_071);
    await t.price(131_071, 1_000);
    await t.fee(131_071, 1_000);
    await t.capAtLeast(400_000);
    await t.maxCap(70_000);
    expect(calls).toEqual([
      ["contract_fit", { range, blocks: 5_000, coin: 70_000, least_cap: 131_071, inbound: 0, dust: 330, denominations: [1, 2], notes: 7 }],
      ["contract_price", { range, cap: 131_071, blocks: 5_000, funded: 1_000 }],
      ["contract_fee", { range, cap: 131_071, blocks: 5_000, funded: 1_000 }],
      ["contract_cap_at_least", { range, sat: 400_000 }],
      ["contract_max_cap", { range, coin: 70_000 }],
    ]);
  });
  test("asked once of the same arguments, again after a failure", async () => {
    let asked = 0;
    let fail = true;
    const ask = memoized(async <T,>() => {
      asked++;
      if (fail) throw new Error("no");
      return 7 as T;
    });
    await expect(ask("m", { a: 1 })).rejects.toThrow("no");
    fail = false;
    expect(await ask("m", { a: 1 })).toBe(7);
    expect(await ask("m", { a: 1 })).toBe(7);
    expect(await ask("m", { a: 2 })).toBe(7);
    expect(asked).toBe(3);
  });
  test("kept up to so many answers, then begun again", async () => {
    let asked = 0;
    const ask = memoized(async <T,>() => (asked++ as T), 2);
    for (const a of [1, 2, 3, 1]) await ask("m", { a });
    expect(asked).toBe(4);
  });
  test("the coins a vault takes whole, the hub's fit asked of each: none of a hub with no range", async () => {
    const ask: Ask = async <T,>(_method: string, args: Record<string, unknown>) => ((args.coin as number) >= 100_000 ? { cap: 1, funded: 1 } : null) as T;
    const q = quote({ coins: [coin, { outpoint: "b:0", value: 500 }] });
    expect(await fitting(ask, q)).toEqual([coin]);
    expect(await fitting(ask, { ...q, range: null })).toEqual([]);
  });
});

describe("what a vault is opened with", () => {
  test("a hub with a range is opened of the terms chosen: the cap, the blocks, the coin, at most the price", () => {
    expect(openingOf(quote(), 2_400, { cap: 131_583, blocks: 12_960, coin: "ab:1" })).toEqual({
      call: "open_chosen_contract",
      args: { hub: "https://hub.example", cap: 131_583, blocks: 12_960, max_price: 2_400, coin: "ab:1" },
    });
  });
  test("a hub with none is opened of its fixed terms, at most its price, no blocks", () => {
    const q = quote({ range: null });
    expect(openingOf(q, q.price, null)).toEqual({ call: "open_contract", args: { hub: "https://hub.example", max_price: 900 } });
  });
  test("an offer declined is of its coin, the first", () => {
    expect(offeredCoin(quote())).toBe("a:0");
    expect(offerDeclined(quote(), "a:0")).toBe(true);
    expect(offerDeclined(quote(), "other:1")).toBe(false);
    expect(offerDeclined(quote(), null)).toBe(false);
    expect(offerDeclined(null, "x")).toBe(false);
    expect(offerDeclined(quote({ coins: [] }), "x")).toBe(false);
  });
});

describe("what it is for (Choose.kt Intent)", () => {
  test("pay at first, kept once she taps one; an older app's FITS and PAY are pay", () => {
    expect(intentOf(null).id).toBe("PAY");
    expect(intentOf("RECEIVE").id).toBe("RECEIVE");
    expect(intentOf("FITS").id).toBe("PAY");
    expect(INTENTS.map((i) => [i.id, i.halves])).toEqual([["PAY", 0], ["BOTH", 4], ["RECEIVE", null]]);
  });
  test("the cover asked: nothing to pay, twice what she puts in for both, the most the coin pays for to receive", () => {
    const [pay, both, receive] = INTENTS as [(typeof INTENTS)[0], (typeof INTENTS)[0], (typeof INTENTS)[0]];
    expect(intentLeast(100_000, 20_000, pay, 1_000_000)).toBe(0);
    expect(intentLeast(100_000, 20_000, both, 1_000_000)).toBe(240_000);
    expect(intentLeast(100_000, 20_000, receive, 1_000_000)).toBe(1_000_000);
    expect(intentLeast(0, 5, both, 1_000_000)).toBe(10);
  });
  test("a coin of 100,000 on a hub of 131,071 to 1,048,575: the smallest contract, twice it, the most", async () => {
    const most = 1_048_575;
    const fit = async (least: number) => {
      const cap = Math.max(least, 131_071);
      return cap <= most ? { cap, funded: 100_000 } : null;
    };
    expect((await intentFit(100_000, 0, INTENTS[0]!, most, fit))?.cap).toBe(131_071);
    expect((await intentFit(100_000, 0, INTENTS[1]!, most, fit))?.cap).toBe(200_000);
    expect((await intentFit(100_000, 0, INTENTS[2]!, most, fit))?.cap).toBe(most);
    // Past the largest: the largest.
    expect((await intentFit(500_000, 400_000, INTENTS[1]!, most, fit))?.cap).toBe(most);
  });
  test("to pay says the smallest contract when the hub's least is more than her part", () => {
    const [pay, both, receive] = INTENTS as [(typeof INTENTS)[0], (typeof INTENTS)[0], (typeof INTENTS)[0]];
    expect(intentSays(pay, 131_071, 100_000, 131_071)).toBe("Smallest contract here: 131,071 sat");
    expect(intentSays(pay, 970_000, 970_000, 131_071)).toBe(pay.says);
    expect(intentSays(both, 131_071, 100_000, 131_071)).toBe(both.says);
    expect(pay.says).toBe("Covers what you put in. Costs the least.");
    expect(both.says).toBe("Twice what you put in, so you can receive too.");
    expect(receive.says).toBe("As much as this coin can pay for, to receive the most.");
  });
  test("of the cap asked, else of the largest the hub allows, else of her part only", async () => {
    const seen: number[] = [];
    const at = async (least: number) => {
      seen.push(least);
      return least === 0 ? { cap: 1, funded: 1 } : null;
    };
    expect(await fitFor(500, 300, at)).toEqual({ cap: 1, funded: 1 });
    expect(seen).toEqual([500, 300, 0]);
    expect(await intentFit(100, 0, INTENTS[1]!, 1_000, async (l) => ({ cap: l, funded: 0 }))).toEqual({ cap: 200, funded: 0 });
  });
});

describe("sliders (Choose.kt capAt, blocksAt)", () => {
  test("a cap in steps of 1,000 but at its ends", () => {
    expect(capAt(131_071 + 400, 131_071, 5_000_000)).toBe(131_071);
    expect(capAt(250_499, 131_071, 5_000_000)).toBe(250_000);
    expect(capAt(250_500, 131_071, 5_000_000)).toBe(251_000);
    expect(capAt(9e9, 131_071, 5_000_000)).toBe(5_000_000);
    expect(capAt(1, 131_071, 100)).toBe(131_071);
  });
  test("blocks in whole days but at its ends", () => {
    expect(blocksAt(4_032, 4_032, 100_000, 144)).toBe(4_032);
    expect(blocksAt(10_000, 4_032, 100_000, 144)).toBe(9_936);
    expect(blocksAt(99_999, 4_032, 100_000, 144)).toBe(99_936);
    expect(blocksAt(1e9, 4_032, 100_000, 144)).toBe(100_000);
    expect(blocksAt(1, 4_032, 100_000, 144)).toBe(4_032);
  });
  test("a day is as many blocks as the network makes: Mutinynet's are 30 seconds", () => {
    expect(blocksPerDay(600)).toBe(144);
    expect(blocksPerDay(30)).toBe(2_880);
    expect(blocksAt(8_000, 4_080, 100_800, 2_880)).toBe(8_640);
    expect(blocksAt(1e9, 4_080, 100_800, 2_880)).toBe(100_800);
    expect(blocksAt(1_000, 4_080, 100_800, 2_880)).toBe(4_080);
  });
});

describe("with no coin, the coin cashed out first (Choose.kt cashOutOwn, cashOutAt)", () => {
  test("its room for fees: a hundredth and 5,000 sat, no more than what is missing", () => {
    expect(cashOutRoom(1_000_000)).toBe(15_000);
    expect(cashOutRoom(3_000)).toBe(3_000);
  });
  test("nothing missing, nothing to cash out", async () => {
    expect(await cashOutOwn(131_071, 5_000_000, 0, stub.price, stub.fit)).toBeNull();
    expect(await cashOutAt(131_071, 5_000_000, 0, stub.price, stub.capAtLeast, 0, stub.fit)).toBeNull();
    expect(await cashOutOwn(5_000_000, 131_071, 500_000, stub.price, stub.fit)).toBeNull();
  });
  test("of her own: what is missing but for the fees, the rest her part", async () => {
    const own = (await cashOutOwn(131_071, 5_000_000, 500_000, stub.price, stub.fit))!;
    expect(own.coin).toBe(500_000 - cashOutRoom(500_000));
    expect(own.funded).toBe(own.coin - PRICE);
  });
  test("of the hub's funds: the price and a small part, the cap asked", async () => {
    const first = (await cashOutAt(131_071, 5_000_000, 500_000, stub.price, stub.capAtLeast, 400_000, stub.fit))!;
    expect(first.coin).toBe(PRICE + 1_000);
    // A hub refusing that cap of so small a coin: the least.
    const bound: Terms = { ...stub, fit: async (c, least) => (least > 131_071 ? { cap: 131_071, funded: 1 } : stub.fit(c, least)) };
    expect((await cashOutAt(131_071, 5_000_000, 500_000, bound.price, bound.capAtLeast, 400_000, bound.fit))!.cap).toBe(131_071);
  });
});

describe("a contract sized (Choose.kt sized)", () => {
  const pay = INTENTS[0]!;
  test("paid by a coin held: the cover her intent asks, her part only for pay", async () => {
    const own = (await sized(stub, 131_071, 67_108_863, coin, 0, false, pay, null, false))!;
    expect(own).toMatchObject({ bought: false, value: 300_000, cap: 295_000, funded: 295_000 });
    expect(own.high).toBeGreaterThanOrEqual(own.low);
    const receive = (await sized(stub, 131_071, 67_108_863, coin, 0, false, INTENTS[2]!, null, false))!;
    expect(receive.cap).toBeGreaterThanOrEqual(own.cap);
    // The cap she chose herself rules her intent.
    expect((await sized(stub, 131_071, 67_108_863, coin, 0, false, pay, 400_000, false))!.cap).toBe(400_000);
  });
  test("with nothing unprotected, what is protected is opened again from her balance; with nothing at all, none", async () => {
    const again = (await sized(stub, 131_071, 67_108_863, null, 0, true, pay, null, false, 500_000))!;
    expect(again).toEqual((await sized(stub, 131_071, 67_108_863, null, 500_000, true, pay, null, false))!);
    expect(again.bought).toBe(true);
    expect(await sized(stub, 131_071, 67_108_863, null, 0, true, pay, null, false, 0)).toBeNull();
  });
  test("no coin and no notes to buy with: none; a coin too small: none", async () => {
    expect(await sized(stub, 131_071, 67_108_863, null, 500_000, false, pay, null, false)).toBeNull();
    expect(await sized(stub, 131_071, 67_108_863, { outpoint: "b:0", value: 4_000 }, 0, false, pay, null, false)).toBeNull();
  });
  test("bought with her balance: a coin of what is missing but for the fees; less of it, the price and a small part", async () => {
    const own = (await sized(stub, 131_071, 67_108_863, null, 500_000, true, pay, null, false))!;
    expect(own).toMatchObject({ bought: true, coin: null, value: 500_000 - cashOutRoom(500_000) });
    const less = (await sized(stub, 131_071, 67_108_863, null, 500_000, true, pay, null, true))!;
    expect(less.value).toBe(PRICE + 1_000);
  });
  test("what the hub then covers: a coin bought comes out of what is held there, her part back", async () => {
    const now = hubCover("h", { hub: "h", available_msat: 500_000_000, pending_msat: 0 }, [], []);
    const own = (await sized(stub, 131_071, 67_108_863, null, now.missing, true, pay, null, false))!;
    const then = after(own, now);
    expect(then.held).toBe(500_000 - own.value + own.funded);
    expect(then.caps).toBe(own.cap);
    expect(then.says).toContain("protected");
    const held = (await sized(stub, 131_071, 67_108_863, coin, 0, false, pay, null, false))!;
    expect(after(held, now).held).toBe(500_000 + held.funded);
  });
  test("a renewal covers what is protected again in place of it, not on top", async () => {
    const all = hubCover("h", { hub: "h", available_msat: 200_000_000, pending_msat: 0 }, [{ hub: "h", state: { type: "protecting" }, covers_msat: 200_000_000, cap: 200_000 } as never], []);
    const again = (await sized(stub, 131_071, 67_108_863, null, 0, true, pay, null, false, 200_000))!;
    const then = after(again, all);
    expect(then.caps).toBe(again.cap);
    expect(then.covered).toBe(Math.min(then.held, again.cap));
    expect(then.room).toBe(again.cap - then.covered);
  });
});

describe("what a sheet shows of what is chosen", () => {
  const chose = { range, coins: [coin, { outpoint: "c:1", value: 900_000 }, { outpoint: "d:2", value: 3_000 }], coin: null, cap: null, missing: 0, buys: false, intent: INTENTS[0]!, less: false, refused: false };
  test("the coins that fit, the smallest first and paying; the price and fee of the contract", async () => {
    const p = await plan(stub, chose);
    expect(p.payers.map((c) => c.outpoint)).toEqual(["a:0", "c:1"]);
    expect(p.coin?.outpoint).toBe("a:0");
    expect(p.price).toBe(PRICE);
    expect(p.fee).toEqual({ opening: 3_000, interest: 0, interest_funded: 0 });
  });
  test("the coin she chose pays, unless it no longer fits", async () => {
    expect((await plan(stub, { ...chose, coin: "c:1" })).coin?.outpoint).toBe("c:1");
    expect((await plan(stub, { ...chose, coin: "d:2" })).coin?.outpoint).toBe("a:0");
  });
  test("no coin that fits and nothing to buy one with: nothing sized", async () => {
    const p = await plan(stub, { ...chose, coins: [{ outpoint: "d:2", value: 3_000 }] });
    expect(p).toMatchObject({ s: null, coin: null, payers: [], fee: null });
  });
  test("refused paying with her balance: a smaller coin to move out, if one", async () => {
    const buy = { ...chose, coins: [], buys: true, missing: 500_000, refused: true };
    const p = await plan(stub, buy);
    expect(p.s?.bought).toBe(true);
    expect(p.smaller?.value).toBe(PRICE + 1_000);
    expect((await plan(stub, { ...buy, less: true })).smaller).toBeNull();
  });
});

describe("what it says", () => {
  test("where the coin goes: parts adding up to it, those of nothing left out, the rest to the network", () => {
    const parts = coinSlices(100_000, 10_000, 30, 25_000, 64_970);
    expect(parts.map((p) => p.label)).toEqual(["Opening fee", "Interest", "Reserve, stays yours", "Into your balance"]);
    expect(parts.reduce((n, p) => n + p.weight, 0)).toBe(100_000);
    expect(parts.at(-1)!.value).toBe("64,970 sat");
    const left = coinSlices(50_000, 10_000, 0, 25_000, 14_700);
    expect(left.map((p) => p.label)).toEqual(["Opening fee", "Reserve, stays yours", "Into your balance", "Network fee"]);
    expect(left.reduce((n, p) => n + p.weight, 0)).toBe(50_000);
  });
  test("a fee is split by who gets it", () => {
    const parts = feeSlices([["Hub", 100], ["Provider", 0], ["Network", 50]], (n) => `${n} msat`);
    expect(parts.map((p) => [p.label, p.value])).toEqual([["Hub", "100 msat"], ["Network", "50 msat"]]);
    expect(new Set(parts.map((p) => p.part)).size).toBe(2);
  });
  test("the time to come back should the hub go silent: usual to a week, long at two", () => {
    expect(exitTint(1_008, 600)).toBe(0);
    expect(exitTint(2_016, 600)).toBe(1);
    expect(exitTint(1_512, 600)).toBeCloseTo(0.5);
    expect(exitWarning(2_016, 600)).toBeNull();
    expect(exitWarning(2_017, 600)).toContain("more than two weeks");
    expect(exitWarning(2_017, 30)).toBeNull();
  });
  test("what it asks of its owner, and the day it ends", () => {
    expect(duty("Dec 12")).toBe("Open the app before Dec 12 to renew.");
    const noon = new Date(2026, 11, 5, 12, 0).getTime() / 1000;
    expect(dayOf(noon + 7 * 86_400, noon)).toBe("Dec 12");
    expect(dayOf(noon - 86_400, noon)).toBe("Yesterday");
    expect(dayOf(noon + 400 * 86_400, noon)).toContain("2028");
  });
});

describe("where a step goes (Home.kt, MoneyHub.kt protectNow)", () => {
  test("a hub's page, asking its protection at once or not", () => {
    expect(heldOf(heldSub("https://hub.example/"))).toEqual({ url: "https://hub.example/", protect: false });
    expect(heldOf(heldSub("https://hub.example/", true))).toEqual({ url: "https://hub.example/", protect: true });
    expect(heldOf("onchain")).toBeNull();
    expect(heldOf(undefined)).toBeNull();
  });
});

// What Android says of the contract on offer, read from its own source so a change there shows here.
describe("the contract offer says what Android's does (Choose.kt)", () => {
  const kotlin = async () => Bun.file("../mobile/android/app/src/main/kotlin/org/licash/wallet/ui/Choose.kt").text();
  test("each intent, its label and what it says", async () => {
    const source = await kotlin();
    for (const i of INTENTS) {
      const found = new RegExp(`${i.id}\\("${i.label}", "([^"]*)", (\\d+uL|null)\\)`).exec(source);
      expect(found?.[1]).toBe(i.says);
      expect(found?.[2]).toBe(i.halves === null ? "null" : `${i.halves}uL`);
    }
  });
  test("the smallest contract, the duty, and what is said with nothing to pay it", async () => {
    const source = (await kotlin()).replace(/"\s*\+\s*"/g, "");
    expect(source).toContain('"Smallest contract here: ${sat(cap)}"');
    expect(source).toContain('"Open the app before $ends to renew."');
    expect(source).toContain(`NO_COIN = "${NO_COIN}"`);
  });
});
