import { describe, expect, test } from "bun:test";
import { msatDigits } from "../src/format";
import { AVAILABLE_IN_LICASH, COMING_BACK_ONCHAIN, ON_ITS_WAY, headline, headlineLabel, OPENING_ROW, RETURNING_ROW, onTheWay, onchainRows, safeSplit, settingUpContract, HELD_ONCHAIN, STALE_SECS, doing, figureSize, gaugeShare, glance, held, openingHub, percentOf, protectionLabel, shieldOf, totalMsat } from "../src/home-logic";
import { ADD_ONCHAIN, CHOOSE_COIN, onchainSub } from "../src/money";
import { exposed, percent, protection } from "../src/everyday";
import { hubCover } from "../src/vault-logic";
import { balance, contract, history } from "./fixtures";
import type { Activity, Balance, Contract } from "../src/types";

const NOW = 1_800_000_000;
const b = (more: Partial<Balance>): Balance => ({ ...balance, notes_msat: 0, notes_pending_msat: 0, onchain: 0, moving: 0, opening: 0, reserved: 0, covered_msat: 0, ...more });
const line = (a: Partial<Activity> & Pick<Activity, "id">): Activity => ({ ...history[0]!, kind: "sent", state: "pending", amount_msat: 42_000_000, at: NOW - 60, ...a });
const vault = (state: Contract["state"], more: Partial<Contract> = {}): Contract => ({ ...contract, state, ...more });
const input = (more: Partial<Parameters<typeof glance>[0]> = {}) => ({ incoming: [], history: [], contracts: [], unpaid: new Set<string>(), problem: null, advanced: true, now: NOW, ...more });

describe("the total and how much of it is protected", () => {
  test("all the wallet holds: notes, bitcoin, and its reserves in vaults", () => {
    expect(totalMsat(b({ notes_msat: 1_000_000, notes_pending_msat: 500, onchain: 2, moving: 3, opening: 4, reserved: 5 }))).toBe(1_000_500 + 14_000);
  });

  test("what comes back from a close counts in the total, and is not only onchain", () => {
    expect(totalMsat(b({ notes_msat: 1_000_000, returning: 25_000 }))).toBe(1_000_000 + 25_000_000);
    expect(held(b({ onchain: 5_000, returning: 25_000 })).onchainOnly).toBe(false);
  });

  test("with no notes, what is coming back or on its way is said, so the total never reads as lost", () => {
    expect(headlineLabel(b({ returning: 149_999 }))).toBe("Coming back onchain");
    expect(headlineLabel(b({ onchain: 11, returning: 149_999, moving: 5 }))).toBe(COMING_BACK_ONCHAIN);
    expect(headlineLabel(b({ opening: 2 }))).toBe("On its way");
    expect(headlineLabel(b({ moving: 40 }))).toBe(ON_ITS_WAY);
    expect(headlineLabel(b({ onchain: 500, moving: 40 }))).toBeNull();
    expect(headlineLabel(b({ onchain: 500 }))).toBeNull();
    expect(headlineLabel(b({ reserved: 3 }))).toBeNull();
    expect(headlineLabel(b({}))).toBeNull();
    expect(headlineLabel(b({ notes_msat: 2_500, returning: 149_999 }))).toBeNull();
    expect(headlineLabel(b({ notes_pending_msat: 1_000, opening: 2 }))).toBeNull();
  });

  test("Home leads with what is in Licash and says where the rest is while there are no notes (Words.kt headline)", () => {
    const notes = b({ notes_msat: 2_500 });
    expect(headline(notes)).toEqual({ figure: "2.5", label: AVAILABLE_IN_LICASH });
    expect(headline({ ...notes, returning: 149_999 })).toEqual({ figure: "2.5", label: AVAILABLE_IN_LICASH });
    expect(headline({ ...notes, opening: 2_000 })).toEqual({ figure: "2.5", label: AVAILABLE_IN_LICASH });
    expect(headline(b({}))).toEqual({ figure: "0", label: AVAILABLE_IN_LICASH });
    expect(headline(b({ onchain: 500 }))).toEqual({ figure: "500", label: null });
    expect(headline(b({ onchain: 500, moving: 40 }))).toEqual({ figure: "500", label: null });
    expect(headline(b({ returning: 149_999 }))).toEqual({ figure: "149,999", label: COMING_BACK_ONCHAIN });
    expect(headline(b({ onchain: 11, returning: 149_999 }))).toEqual({ figure: "150,010", label: COMING_BACK_ONCHAIN });
    expect(headline(b({ opening: 2 }))).toEqual({ figure: "2", label: ON_ITS_WAY });
    expect(headline(b({ moving: 40 }))).toEqual({ figure: "40", label: ON_ITS_WAY });
    expect(headline(b({ reserved: 3 }))).toEqual({ figure: "0", label: AVAILABLE_IN_LICASH });
    expect(headline(b({ notes_pending_msat: 1_000 }))).toEqual({ figure: "0", label: AVAILABLE_IN_LICASH });
  });

  test("the words are Android's (Words.kt)", async () => {
    const kotlin = await Bun.file("../mobile/android/app/src/main/kotlin/org/licash/wallet/ui/Words.kt").text();
    for (const [name, value] of [["COMING_BACK_ONCHAIN", COMING_BACK_ONCHAIN], ["ON_ITS_WAY", ON_ITS_WAY], ["AVAILABLE_IN_LICASH", AVAILABLE_IN_LICASH]] as const) {
      expect(kotlin).toContain(`const val ${name} = "${value}"`);
    }
  });

  test("the shield: none with nothing held, all when nothing is exposed, none when nothing is covered", () => {
    expect(shieldOf(held(b({})))).toBeNull();
    expect(shieldOf(held(b({ notes_msat: 5_000_000, covered_msat: 5_000_000 })))).toBe("all");
    expect(shieldOf(held(b({ notes_msat: 5_000_000 })))).toBe("none");
    expect(shieldOf(held(b({ notes_msat: 5_000_000, covered_msat: 2_000_000 })))).toBe("some");
    // Bitcoin is the wallet's own: protected.
    expect(shieldOf(held(b({ onchain: 100 })))).toBe("all");
  });

  test("the words under the gauge", () => {
    expect(protectionLabel(held(b({})))).toBeNull();
    expect(protectionLabel(held(b({ notes_msat: 5_000_000, covered_msat: 5_000_000 })))).toBe("Protected");
    expect(protectionLabel(held(b({ notes_msat: 5_000_000 })))).toBe("Not protected");
    expect(protectionLabel(held(b({ notes_msat: 5_000_000, covered_msat: 2_000_000 })))).toBe("40% protected");
  });

  test("bitcoin onchain and nothing in Licash is held onchain, not protected", () => {
    const only = held(b({ onchain: 500_000 }));
    expect(protectionLabel(only)).toBe(HELD_ONCHAIN);
    expect(protectionLabel(only)).toBe("Held onchain");
    // Any note, cover, contract being opened or reserve in Licash: today's words.
    expect(protectionLabel(held(b({ onchain: 500_000, notes_msat: 500 })))).toBe("Protected");
    expect(protectionLabel(held(b({ onchain: 500_000, notes_pending_msat: 5_000_000 })))).toBe("99% protected");
    expect(protectionLabel(held(b({ onchain: 500_000, opening: 1_000 })))).toBe("Protected");
    expect(protectionLabel(held(b({ onchain: 500_000, reserved: 1_000 })))).toBe("Protected");
    expect(protectionLabel(held(b({ onchain: 500_000, notes_msat: 5_000_000, covered_msat: 5_000_000 })))).toBe("Protected");
    // Nothing onchain: nothing to say of it.
    expect(protectionLabel(held(b({ opening: 1_000 })))).toBe("Protected");
    expect(protectionLabel(held(b({})))).toBeNull();
  });

  test("less than the least payout (512 sat) on credit beside protected money is not said", () => {
    const h = held(b({ notes_msat: 5_000_500, covered_msat: 5_000_000 }));
    expect(shieldOf(h)).toBe("all");
    expect(gaugeShare(h)).toBe(1);
    // A whole sat, up to 511: the same. 512 is said, and never rounded to all.
    expect(shieldOf({ protected: 999_000_000, open: 511_000 })).toBe("all");
    expect(percentOf({ protected: 999_000_000, open: 511_000 })).toBe(100);
    expect(shieldOf({ protected: 999_000_000, open: 512_000 })).toBe("some");
    expect(percentOf({ protected: 999_000_000, open: 512_000 })).toBe(99);
    // Nothing protected: any amount is not protected.
    expect(shieldOf({ protected: 0, open: 511_000 })).toBe("none");
    expect(protectionLabel(held(b({ notes_msat: 511_000 })))).toBe("Not protected");
    expect(protectionLabel(held(b({ onchain: 500_000, notes_msat: 511_000 })))).toBe("Protected");
  });

  test("110,533.936 sat held with 110,532 covered leaves nothing said not protected", () => {
    const bal = b({ notes_msat: 110_533_936, covered_msat: 110_532_000 });
    const h = held(bal);
    expect(h.open).toBe(1_936);
    expect(shieldOf(h)).toBe("all");
    expect(percentOf(h)).toBe(100);
    expect(protectionLabel(h)).toBe("Protected");
    const p = protection(bal);
    expect(exposed(p)).toBe(0);
    expect(percent(p)).toBe(100);
    expect(hubCover("h", { hub: "h", available_msat: 110_533_936, pending_msat: 0 }, [vault({ type: "protecting" }, { hub: "h", cap: 200_000, covers_msat: 110_532_000 })], []).exposed).toBe(0);
  });

  test("never 0% with some protected, nor 100% with some not", () => {
    expect(percentOf({ protected: 1_000, open: 999_000_000 })).toBe(1);
    expect(percentOf({ protected: 999_000_000, open: 600_000 })).toBe(99);
    expect(percentOf({ protected: 0, open: 0 })).toBe(0);
  });

  test("the figure in sat, a part of one to three decimals; smaller once long", () => {
    expect(msatDigits(1_234_567_000)).toBe("1,234,567");
    expect(msatDigits(1_500)).toBe("1.5");
    expect(msatDigits(1_001)).toBe("1.001");
    expect(figureSize("123,456")).toBe("large");
    expect(figureSize("12,345,678")).toBe("medium");
    expect(figureSize("123,456,789,012")).toBe("small");
  });
});

describe("what is going on", () => {
  test("nothing under way, nothing said", () => {
    expect(glance(input({ history: [line({ id: "a", state: "done" })] }))).toBeNull();
  });

  test("one payment under way is itself, said by what it does", () => {
    const sent = line({ id: "a" });
    expect(glance(input({ history: [sent] }))).toEqual({ type: "one", text: "Sending 42,000 sat", activity: sent, coming: false });
    expect(glance(input({ history: [line({ id: "b", kind: "invoice" })] }))).toMatchObject({ text: "Receiving 42,000 sat" });
    expect(glance(input({ history: [line({ id: "c", kind: "swap" })] }))).toMatchObject({ text: "Moving 42,000 sat" });
    expect(glance(input({ history: [line({ id: "d", kind: "refreshed" })] }))).toMatchObject({ text: "Refreshing your balance" });
    expect(glance(input({ history: [line({ id: "s", kind: "sent_to_self" })], advanced: false }))).toMatchObject({ text: "Paying yourself" });
    // Notes refreshed are told in advanced mode only.
    expect(glance(input({ history: [line({ id: "d", kind: "refreshed" })], advanced: false }))).toBeNull();
    expect(glance(input({ history: [line({ id: "h", kind: "hub_backup" })] }))).toMatchObject({ text: "Hub backup" });
    expect(glance(input({ history: [line({ id: "h", kind: "hub_backup" })], advanced: false }))).toBeNull();
  });

  test("a bearer note waiting is in limbo, not a payment under way", () => {
    expect(glance(input({ history: [line({ id: "e", kind: "bearer" })] }))).toBeNull();
    expect(doing(line({ id: "e", kind: "bearer" }), false)).toBe("Making a bearer note");
  });

  test("a payment seen coming on Bitcoin is receiving, whatever its kind", () => {
    const coming = line({ id: "x", kind: "onchain", state: "pending", amount_msat: 150_000_000 });
    expect(glance(input({ incoming: [coming] }))).toEqual({ type: "one", text: "Receiving 150,000 sat", activity: coming, coming: true });
    expect(doing({ kind: "sent", amount_msat: 1000 }, true)).toBe("Receiving 1 sat");
  });

  test("what comes back onchain from a close is told with its amount, after payments and before a vault being opened", () => {
    expect(glance(input({ returning: 25_000 }))).toEqual({ type: "returning", text: "Returning 25,000 sat onchain", amount: 25_000 });
    expect(glance(input({ returning: 25_000, history: [line({ id: "a" })] }))).toMatchObject({ type: "one", text: "Sending 42,000 sat" });
    const opening = vault({ type: "opening" }, { id: "c2", hub: "https://h.example", step: { type: "uploading" } });
    expect(glance(input({ returning: 25_000, contracts: [opening], problem: "late" }))).toMatchObject({ type: "returning" });
    expect(glance(input({ returning: 0 }))).toBeNull();
  });

  test("several are counted, those coming with those under way", () => {
    expect(glance(input({ incoming: [line({ id: "x", kind: "onchain" })], history: [line({ id: "a" })] }))).toEqual({ type: "many", text: "2 in progress", count: 2 });
  });

  test("left out: older than a week, and a deposit never paid", () => {
    const old = line({ id: "old", at: NOW - STALE_SECS - 1 });
    const unpaid = line({ id: "m", kind: "moved" });
    expect(glance(input({ history: [old] }))).toBeNull();
    expect(glance(input({ history: [unpaid], unpaid: new Set(["moved:m"]) }))).toBeNull();
    expect(glance(input({ history: [unpaid] }))).toMatchObject({ type: "one" });
    // No time known: as new as now.
    expect(glance(input({ history: [line({ id: "n", at: null })] }))).toMatchObject({ type: "one" });
  });

  test("a vault being opened: its line is left out for it, after payments under way", () => {
    const opening = vault({ type: "opening" }, { id: "c2", hub: "https://h.example", step: { type: "uploading" } });
    const row = line({ id: "c2", kind: "contract" });
    expect(openingHub([opening])).toBe("https://h.example");
    expect(glance(input({ contracts: [opening], history: [row] }))).toEqual({ type: "protecting", text: "Opening a contract", hub: "https://h.example" });
    expect(glance(input({ contracts: [opening], history: [row, line({ id: "a" })] }))).toMatchObject({ type: "one", text: "Sending 42,000 sat" });
    // One that reports no step is not the app opening it: its line says so.
    const quiet = { ...opening, step: null };
    expect(openingHub([quiet])).toBeNull();
    expect(glance(input({ contracts: [quiet], history: [row] }))).toMatchObject({ type: "one", text: "Opening a contract" });
  });

  test("a look that fell short comes last", () => {
    expect(glance(input({ problem: "Bitcoin did not answer" }))).toEqual({ type: "behind", text: "Not up to date", reason: "Bitcoin did not answer" });
    expect(glance(input({ problem: "x", history: [line({ id: "a" })] }))).toMatchObject({ type: "one" });
  });
});

describe("bitcoin being opened is told apart from what is onchain (Words.kt safeSplit, onTheWay)", () => {
  test("the protected part splits into onchain, opening, contracts and reserve", () => {
    expect(safeSplit({ protected: 160_000_000, reserved: 0 }, 110_000_000, 40_000_000)).toEqual({ bitcoin: 110_000_000, contracts: 10_000_000, reserved: 0, opening: 40_000_000 });
    expect(safeSplit({ protected: 160_000_000, reserved: 0 }, 110_000_000)).toEqual({ bitcoin: 110_000_000, contracts: 50_000_000, reserved: 0, opening: 0 });
    // Never more than is protected.
    expect(safeSplit({ protected: 6, reserved: 0 }, 5, 9)).toEqual({ bitcoin: 5, contracts: 0, reserved: 0, opening: 1 });
  });
  test("what is on its way has its own row, named for a contract being opened", () => {
    expect(onTheWay({ moving: 30_000, opening: 10_000 }, true)).toEqual({ label: OPENING_ROW, amount: 40_000 });
    expect(onTheWay({ moving: 30_000, opening: 10_000 }, false)).toEqual({ label: "Being added", amount: 40_000 });
    expect(onTheWay({ moving: 0, opening: 0 }, true)).toBeNull();
    expect(onTheWay({ moving: 0, opening: 0, returning: 25_000 }, true)).toEqual({ label: RETURNING_ROW, amount: 25_000 });
    expect(onTheWay({ moving: 3_000, opening: 0, returning: 25_000 }, false)).toEqual({ label: "Being added", amount: 28_000 });
    expect(settingUpContract([])).toBe(false);
  });
});

describe("the Balance page's Onchain row (Money.kt onchainSub)", () => {
  test("offers a contract with the one coin there is, and else asks for a coin", () => {
    expect(onchainSub(b({ onchain: 500 }), false, true)).toBe(ADD_ONCHAIN);
    expect(onchainSub(b({ onchain: 500 }), false, false)).toBe(CHOOSE_COIN);
    expect(onchainSub(b({ onchain: 500 }), false, false, true)).toBeNull();
    expect(onchainSub(b({ onchain: 500 }), false, true, true)).toBeNull();
    expect(onchainSub(b({}), false, false)).toBeNull();
    expect(onchainSub(b({ onchain: 500 }), true, true)).toBeNull();
    expect(onchainSub(b({ onchain: 500, moving: 40 }), false, true)).toBeNull();
  });

  test("the row opens the Onchain page, and offering a contract is its own action on both", async () => {
    const kotlin = await Bun.file("../mobile/android/app/src/main/kotlin/org/licash/wallet/ui/Money.kt").text();
    const web = await Bun.file("src/money.tsx").text();
    expect(kotlin).toContain("onClick = { go(ON_BITCOIN) },");
    expect(kotlin).toContain('testTag("onchain-offer")');
    expect(web).toContain('onClick={() => router.push({ page: "money", sub: "onchain" })}');
    expect(web).toContain('testid="onchain-offer"');
    expect(web).not.toContain("coin ? setOffering(true) : router.push");
  });

  test("the words are Android's", async () => {
    const kotlin = await Bun.file("../mobile/android/app/src/main/kotlin/org/licash/wallet/ui/Money.kt").text();
    expect(kotlin).toContain(`const val ADD_ONCHAIN = "${ADD_ONCHAIN}"`);
    expect(kotlin).toContain(`const val CHOOSE_COIN = "${CHOOSE_COIN}"`);
  });
});

describe("the Onchain page's rows explain its total (Words.kt onchainRows)", () => {
  test("the coins going into a contract are told apart, in the rows' order, none at zero", () => {
    const held = b({ onchain: 139_379, opening_coins: 100_000, fees: 5_000, moving: 3_000, opening: 2_000 });
    expect(onchainRows(held, 7)).toEqual([
      ["In your wallet", 139_379, "kept"],
      ["Of it, going into your contract", 100_000, "into-contract"],
      ["Of it, kept for fees", 5_000, "fees"],
      ["Being added", 3_000, "moving"],
      ["Change coming back", 2_000, "change"],
      ["Arriving", 7, "coming"],
    ]);
    expect(onchainRows(b({ returning: 25_000 }), 0)).toEqual([["Coming back from contracts", 25_000, "returning"]]);
    expect(onchainRows(b({ onchain: 17_400 }), 0)).toEqual([["In your wallet", 17_400, "kept"]]);
    expect(onchainRows(b({}), 0)).toEqual([]);
  });
});
