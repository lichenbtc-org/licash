// U12: a vault is opened as Android opens it (Choose.kt, MoneyHub.kt, Engine.kt
// `openContract`). The pricing is the core's (contract_price and the rest,
// which the desktop host does not call), ported: its cases here are those of
// the core's own tests (apps/mobile/core/src/wallet/contracts.rs), so a drift
// from the core is caught here. The sizing is Choose.kt's, case by case.

import { describe, expect, test } from "bun:test";
import {
  INTENTS,
  after,
  blocksAt,
  capAt,
  capAtLeast,
  cashOutAt,
  cashOutOwn,
  cashOutRoom,
  coinSplit,
  contractFee,
  contractFit,
  contractPrice,
  dayOf,
  duty,
  exitTint,
  exitWarning,
  fitFor,
  fitting,
  fundable,
  intentFit,
  intentLeast,
  intentOf,
  maxCap,
  offerDeclined,
  offeredCoin,
  openingOf,
  sized,
  termsOf,
} from "../src/choose-logic";
import { hubCover, heldOf, heldSub } from "../src/vault-logic";
import type { ContractQuote, ContractRange } from "../src/types";
import { contractQuote } from "./fixtures";

/** The core's test range (contracts.rs `range()`). */
const range: ContractRange = {
  min_cap: 131_071,
  max_cap: 67_108_863,
  min_blocks: 432,
  max_blocks: 26_280,
  per_coin: 2,
  reserve: 20_000,
  fee: 3_000,
  ppm_year: 10_000,
  ppm_year_funded: 0,
  year_blocks: 52_560,
};
const wide = Array.from({ length: 32 }, (_, i) => 2 ** i);
const fit = (coin: number, least: number) => contractFit(range, 26_280, coin, least, 330, wide, 32);
/** A quote of a hub with that range and a keyset of powers of two, whose coin of 300,000 sat a vault takes whole. */
const realistic: ContractQuote = { ...contractQuote, range, dust: 330, denominations: wide, funded_notes: 32, suggested_blocks: 26_280, coins: [{ outpoint: "a:0", value: 300_000 }] };
const pays = (cap: number, funded: number) => funded + contractPrice(range, cap, 26_280, funded);

describe("the core's pricing of a range, as the app prices a contract chosen", () => {
  test("prices as the hub does (the_app_prices_a_contract_chosen_as_its_hub_does)", () => {
    expect(contractPrice(range, 16_777_215, 26_280, 0)).toBe(106_886);
    expect(contractPrice(range, 131_071, 1_000, 0)).toBe(23_024);
    const fee = contractFee(range, 16_777_215, 26_280, 8_388_607);
    expect([fee.opening, fee.interest, fee.interest_funded]).toEqual([3_000, 41_943, 0]);
    expect(contractPrice(range, 16_777_215, 26_280, 8_388_607)).toBe(20_000 + 3_000 + 41_943);
    // A cap past what a hub could offer: priced as the most.
    expect(contractPrice(range, 2 ** 40, 26_280, 0)).toBe(contractPrice(range, 4_294_967_295, 26_280, 0));
  });
  test("the smallest cap of at least so much, the largest a coin pays", () => {
    expect(capAtLeast(range, 0)).toBe(131_071);
    expect(capAtLeast(range, 131_100)).toBe(131_583);
    expect(capAtLeast(range, 5_000_000)).toBe(5_000_000);
    expect(capAtLeast(range, 67_108_864)).toBeNull();
    expect(maxCap(range, 10_000_000)).toBe(20_000_000);
    expect(maxCap(range, 65_535)).toBeNull();
  });
  test("interest rounds down, over the year the range counts by", () => {
    const r = { ...range, ppm_year: 20_000, ppm_year_funded: 10_000, year_blocks: 52_560 };
    // 2% a year of the hub's 100,000 sat over half a year: 1,000; 1% of her 50,000: 250.
    expect(contractFee(r, 150_000, 26_280, 50_000)).toEqual({ opening: 3_000, interest: 1_000, interest_funded: 250 });
    expect(contractFee(r, 150_000, 1, 0).interest).toBe(0);
  });
  test("a coin pays for a contract of her part whole (a_contract_chosen_is_of_her_part_its_coin_takes_whole)", () => {
    // A coin of 70 k sat takes the least, 131,071 sat, all but the price hers, none of it left over.
    const small = fit(70_000, 131_071)!;
    expect(small.cap).toBe(131_071);
    expect(70_000 - pays(small.cap, small.funded)).toBeLessThan(330);
    // The 10 M sat coin: a cap of her part, under 512 sat more to make one.
    const big = fit(10_000_000, 131_071)!;
    expect(big.cap - big.funded).toBeLessThan(512);
    expect(10_000_000 - pays(big.cap, big.funded)).toBeLessThan(330);
    // Or a cap she asks at least, the hub funding the rest.
    const asked = fit(10_000_000, 16_777_215)!;
    expect(asked.cap).toBe(16_777_215);
    expect(10_000_000 - pays(asked.cap, asked.funded)).toBeLessThan(330);
    // Too small a coin for the least, or beyond the largest contract.
    expect(fit(23_000, 131_071)).toBeNull();
    expect(fit(1_000_000_000, 131_071)).toBeNull();
  });
  test("her part is what her hub's notes make exactly", () => {
    const twos = Array.from({ length: 12 }, (_, i) => 2 ** i);
    expect(fundable(twos, 32, 65_535)).toBe(64_512);
    const rounded = contractFit(range, 26_280, 100_000, 131_071, 330, twos, 32);
    if (rounded) expect(fundable(twos, 32, rounded.funded)).toBe(rounded.funded);
  });
});

describe("what a vault is opened with", () => {
  const quote = (over: Partial<ContractQuote> = {}): ContractQuote => ({ ...realistic, ...over });
  test("a hub with a range is opened of the terms chosen: the cap, the blocks, the coin, at most the price", () => {
    const q = quote();
    expect(openingOf(q, 2_400, { cap: 131_583, blocks: 12_960, coin: "ab:1" })).toEqual({
      call: "open_chosen_contract",
      args: { hub: "https://hub.example", cap: 131_583, blocks: 12_960, max_price: 2_400, coin: "ab:1" },
    });
  });
  test("a hub with none is opened of its fixed terms, at most its price, no blocks", () => {
    const q = quote({ range: null });
    expect(openingOf(q, q.price, null)).toEqual({ call: "open_contract", args: { hub: "https://hub.example", max_price: 900 } });
  });
  test("the hub that opened for its least blocks whatever was shown: a range shows terms that are then opened", () => {
    // The Mutinynet hub: 4,032 to 100,000 blocks, a cap of 131,071 at least. The quote's blocks and protection are the suggested ones.
    const mutiny: ContractRange = { ...range, min_blocks: 4_032, max_blocks: 100_000, per_coin: 4_294_967_295, max_cap: 2_147_483_647 };
    const q = quote({ range: mutiny, suggested_blocks: 99_999, blocks: 99_999, coins: [{ outpoint: "ab:0", value: 2_000_000 }] });
    const terms = termsOf(q, mutiny, q.suggested_blocks);
    const own = terms.fit(2_000_000, 0)!;
    expect(own.cap).toBeGreaterThanOrEqual(131_071);
    const chosen = { cap: own.cap, blocks: q.suggested_blocks, coin: "ab:0" };
    const opening = openingOf(q, contractPrice(mutiny, own.cap, chosen.blocks, own.funded), chosen);
    expect(opening.call).toBe("open_chosen_contract");
    expect(opening.args).toMatchObject({ blocks: 99_999 });
  });
  test("the coins a vault takes whole: none of a hub with no range", () => {
    expect(fitting(realistic)).toHaveLength(1);
    expect(fitting({ ...realistic, range: null })).toEqual([]);
    expect(fitting({ ...realistic, coins: [{ outpoint: "x:0", value: 500 }] })).toEqual([]);
  });
  test("an offer declined is of its coin, the first", () => {
    expect(offeredCoin(contractQuote)).toBe(contractQuote.coins[0]!.outpoint);
    expect(offerDeclined(contractQuote, contractQuote.coins[0]!.outpoint)).toBe(true);
    expect(offerDeclined(contractQuote, "other:1")).toBe(false);
    expect(offerDeclined(contractQuote, null)).toBe(false);
    expect(offerDeclined(null, "x")).toBe(false);
    expect(offerDeclined({ ...contractQuote, coins: [] }, "x")).toBe(false);
  });
});

describe("what it is for (Choose.kt Intent)", () => {
  test("pay at first, kept once she taps one; an older app's FITS and PAY are pay", () => {
    expect(intentOf(null).id).toBe("PAY");
    expect(intentOf("RECEIVE").id).toBe("RECEIVE");
    expect(intentOf("FITS").id).toBe("PAY");
    expect(INTENTS.map((i) => [i.id, i.halves])).toEqual([["PAY", 0], ["BOTH", 3], ["RECEIVE", 6]]);
  });
  test("the cover asked: half again what she puts in, or twice, in halves", () => {
    const [pay, both, receive] = INTENTS as [(typeof INTENTS)[0], (typeof INTENTS)[0], (typeof INTENTS)[0]];
    expect(intentLeast(100_000, 20_000, pay)).toBe(0);
    expect(intentLeast(100_000, 20_000, both)).toBe(180_000);
    expect(intentLeast(100_000, 20_000, receive)).toBe(360_000);
    expect(intentLeast(0, 5, both)).toBe(7);
  });
  test("of the cap asked, else of the largest the hub allows, else of her part only", () => {
    const seen: number[] = [];
    const at = (least: number) => {
      seen.push(least);
      return least === 0 ? { cap: 1, funded: 1 } : null;
    };
    expect(fitFor(500, 300, at)).toEqual({ cap: 1, funded: 1 });
    expect(seen).toEqual([500, 300, 0]);
    expect(intentFit(100, 0, INTENTS[1]!, 10, (l) => ({ cap: l, funded: 0 }))).toEqual({ cap: 150, funded: 0 });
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
    expect(blocksAt(4_032, 4_032, 100_000)).toBe(4_032);
    expect(blocksAt(10_000, 4_032, 100_000)).toBe(9_936);
    expect(blocksAt(99_999, 4_032, 100_000)).toBe(99_936);
    expect(blocksAt(1e9, 4_032, 100_000)).toBe(100_000);
    expect(blocksAt(1, 4_032, 100_000)).toBe(4_032);
  });
});

describe("with no coin, the coin cashed out first (Choose.kt cashOutOwn, cashOutAt)", () => {
  const terms = termsOf(realistic, range, 26_280);
  test("its room for fees: a hundredth and 5,000 sat, no more than what is missing", () => {
    expect(cashOutRoom(1_000_000)).toBe(15_000);
    expect(cashOutRoom(3_000)).toBe(3_000);
  });
  test("nothing missing, nothing to cash out", () => {
    expect(cashOutOwn(131_071, 5_000_000, 0, terms.price, terms.fit)).toBeNull();
    expect(cashOutAt(131_071, 5_000_000, 0, terms.price, terms.capAtLeast, 0, terms.fit)).toBeNull();
    expect(cashOutOwn(5_000_000, 131_071, 500_000, terms.price, terms.fit)).toBeNull();
  });
  test("of her own: what is missing but for the fees, the rest her part", () => {
    const own = cashOutOwn(131_071, 5_000_000, 500_000, terms.price, terms.fit)!;
    expect(own.coin).toBe(500_000 - cashOutRoom(500_000));
    expect(own.cap).toBeGreaterThanOrEqual(131_071);
    expect(own.coin).toBeGreaterThanOrEqual(own.funded);
  });
  test("of the hub's funds: the price and a small part, the cap asked (of a hub with no bound on it by the coin)", () => {
    const free = { ...range, per_coin: 4_294_967_295 };
    const t = termsOf(realistic, free, 26_280);
    const first = cashOutAt(131_071, 5_000_000, 500_000, t.price, t.capAtLeast, 400_000, t.fit)!;
    expect(first.cap).toBe(capAtLeast(free, 400_000)!);
    expect(first.coin).toBe(t.price(first.cap, 1_000) + 1_000);
    // A hub bounding the cap by the coin refuses it: the least.
    expect(cashOutAt(131_071, 5_000_000, 500_000, terms.price, terms.capAtLeast, 400_000, terms.fit)!.cap).toBe(131_071);
  });
});

describe("a contract sized (Choose.kt sized)", () => {
  const terms = termsOf(realistic, range, 26_280);
  const coin = realistic.coins[0]!;
  test("paid by a coin held: the cover her intent asks, her part only for pay", () => {
    const pay = sized(terms, 131_071, 67_108_863, coin, 0, false, INTENTS[0]!, null, false)!;
    expect(pay).toMatchObject({ bought: false, value: 300_000 });
    expect(pay.high).toBeGreaterThanOrEqual(pay.low);
    const receive = sized(terms, 131_071, 67_108_863, coin, 0, false, INTENTS[2]!, null, false)!;
    expect(receive.cap).toBeGreaterThanOrEqual(pay.cap);
    // The cap she chose herself rules her intent.
    const asked = sized(terms, 131_071, 67_108_863, coin, 0, false, INTENTS[0]!, 400_000, false)!;
    expect(asked.cap).toBe(capAtLeast(range, 400_000)!);
  });
  test("no coin and no notes to buy with: none", () => {
    expect(sized(terms, 131_071, 67_108_863, null, 500_000, false, INTENTS[0]!, null, false)).toBeNull();
  });
  test("a coin too small: none", () => {
    expect(sized(terms, 131_071, 67_108_863, { outpoint: "b:0", value: 10_000 }, 0, false, INTENTS[0]!, null, false)).toBeNull();
  });
  test("bought with her balance: a coin of what is missing but for the fees; less of it, the price and a small part", () => {
    const own = sized(terms, 131_071, 67_108_863, null, 500_000, true, INTENTS[0]!, null, false)!;
    expect(own).toMatchObject({ bought: true, coin: null });
    expect(own.value).toBe(500_000 - cashOutRoom(500_000));
    const less = sized(terms, 131_071, 67_108_863, null, 500_000, true, INTENTS[0]!, null, true)!;
    expect(less.bought).toBe(true);
    expect(less.value).toBeLessThan(own.value);
  });
  test("what the hub then covers: a coin bought comes out of what is held there, her part back", () => {
    const now = hubCover("h", { hub: "h", available_msat: 500_000_000, pending_msat: 0 }, [], []);
    const own = sized(terms, 131_071, 67_108_863, null, now.missing, true, INTENTS[0]!, null, false)!;
    const then = after(own, now);
    expect(then.held).toBe(500_000 - own.value + own.funded);
    expect(then.caps).toBe(own.cap);
    expect(then.says).toContain("protected");
    // Held on Bitcoin, nothing leaves the balance.
    const held = sized(terms, 131_071, 67_108_863, coin, 0, false, INTENTS[0]!, null, false)!;
    expect(after(held, now).held).toBe(500_000 + held.funded);
  });
});

describe("what it says", () => {
  test("where the coin goes", () => {
    expect(coinSplit(100_000, 5_000, 20_000, 74_000)).toBe(
      "Your 100,000 sat: 5,000 sat cost, 74,000 sat into your balance to spend, 20,000 sat into it in reserve until the vault ends, and 1,000 sat left over pays the network fee. The opening fee is the same at any size, so a larger deposit puts more of it into your balance.",
    );
    expect(coinSplit(100, 50, 50, 10)).not.toContain("left over");
  });
  test("the time to come back should the hub go silent: usual to a week, long at two", () => {
    expect(exitTint(1_008, 600)).toBe(0);
    expect(exitTint(2_016, 600)).toBe(1);
    expect(exitTint(1_512, 600)).toBeCloseTo(0.5);
    expect(exitWarning(2_016, 600)).toBeNull();
    expect(exitWarning(2_017, 600)).toContain("more than two weeks");
    // Mutinynet's blocks come every 30 seconds.
    expect(exitWarning(2_017, 30)).toBeNull();
  });
  test("what it asks of its owner, and the day it ends", () => {
    expect(duty("Dec 12")).toBe("Open Licash now and then, and before it ends on Dec 12.");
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
