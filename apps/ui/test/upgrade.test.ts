import { describe, expect, test } from "bun:test";
import { setupPage } from "../src/setup";
import { givenUpLines, keptLines } from "../src/upgrade";
import { upgrade } from "./fixtures";

describe("a wallet from before value notes", () => {
  test("is offered the upgrade, not a first run, when the wallet did not open", () => {
    expect(setupPage({ open: false, upgrade })).toBe("partial");
    expect(setupPage({ open: false, upgrade: null })).toBe("welcome");
    expect(setupPage({ open: true, upgrade })).toBe("home");
  });

  test("says what is kept", () => {
    expect(keptLines(upgrade)).toEqual([
      ["Coins on Bitcoin (2)", "150,000 sat"],
      ["Cold storage coins (1)", "40,000 sat"],
    ]);
    expect(keptLines({ ...upgrade, cold: null, unconfirmed_spends: 2 }).map(([label]) => label)).toEqual(["Coins on Bitcoin (2)", "Transactions not yet confirmed, sent again"]);
  });

  test("says what is given up, in the amounts the view says everywhere", () => {
    expect(givenUpLines(upgrade)).toEqual([
      ["Notes at hub.example (3)", "12,500 sat"],
      ["Contracts not ended (1)", "200,000 sat"],
      ["Payouts under way", "1"],
    ]);
    const owed = givenUpLines({ ...upgrade, notes: [{ hub: "https://hub.example", count: 1, msat: 1_500 }], contracts: { count: 0, total: 0 }, payouts: 0, deposits: 2, owed_locks: 1 });
    expect(owed).toEqual([
      ["Notes at hub.example (1)", "1.5 sat"],
      ["Deposits under way", "2"],
      ["Payments owed", "1"],
    ]);
  });

  test("keeps a count out of the amount, and names an onion hub short", () => {
    const big = {
      ...upgrade,
      coins: { count: 18, total: 5_772_990 },
      notes: [{ hub: "http://qydin6isfw7h6h53pawobstqyag3y2yt4dr4e3mmsliarjku4pnrtid.onion", count: 27, msat: 27_201_711_550 }],
      contracts: { count: 8, total: 10_224_746 },
    };
    expect(keptLines(big)[0]).toEqual(["Coins on Bitcoin (18)", "5,772,990 sat"]);
    expect(givenUpLines(big).slice(0, 2)).toEqual([
      ["Notes at qydin6is….onion (27)", "27,201,711.55 sat"],
      ["Contracts not ended (8)", "10,224,746 sat"],
    ]);
  });

  test("gives up nothing when it holds nothing", () => {
    const empty = { ...upgrade, notes: [], contracts: { count: 0, total: 0 }, payouts: 0, pending: false };
    expect(givenUpLines(empty)).toEqual([]);
  });
});
