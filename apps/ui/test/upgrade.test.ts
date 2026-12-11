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
      ["Coins on Bitcoin", "2, 150,000 sat"],
      ["Cold storage coins", "1, 40,000 sat"],
    ]);
    expect(keptLines({ ...upgrade, cold: null, unconfirmed_spends: 2 }).map(([label]) => label)).toEqual(["Coins on Bitcoin", "Transactions not yet confirmed, sent again"]);
  });

  test("says what is given up, in the amounts the view says everywhere", () => {
    expect(givenUpLines(upgrade)).toEqual([
      ["Notes at hub.example", "3, 12,500 sat"],
      ["Contracts not known to be ended", "1, 200,000 sat"],
      ["Payouts under way", "1"],
    ]);
    const owed = givenUpLines({ ...upgrade, notes: [{ hub: "https://hub.example", count: 1, msat: 1_500 }], contracts: { count: 0, total: 0 }, payouts: 0, deposits: 2, owed_locks: 1 });
    expect(owed).toEqual([
      ["Notes at hub.example", "1, 1.5 sat"],
      ["Deposits under way", "2"],
      ["Payments owed", "1"],
    ]);
  });

  test("gives up nothing when it holds nothing", () => {
    const empty = { ...upgrade, notes: [], contracts: { count: 0, total: 0 }, payouts: 0, pending: false };
    expect(givenUpLines(empty)).toEqual([]);
  });
});
