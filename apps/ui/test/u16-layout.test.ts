// U16: what the phone layout took from Android's Receive.kt and Home.kt.

import { describe, expect, test } from "bun:test";
import { MAX_MEMO, invoiceWords, memoOf } from "../src/receive-logic";
import { stepIcon } from "../src/vaults";

describe("an invoice's memo (Receive.kt memoOf)", () => {
  test("its words one space apart, none if blank", () => {
    expect(memoOf("  rent   for  december ")).toBe("rent for december");
    expect(memoOf("   ")).toBeNull();
    expect(memoOf("")).toBeNull();
  });
  test("at most as many characters as the hub takes", () => {
    expect(memoOf("x".repeat(MAX_MEMO + 50))).toHaveLength(MAX_MEMO);
  });
});

describe("what the payer of an invoice pays and the wallet gets (Receive.kt invoiceWords)", () => {
  test("only what differs from the amount", () => {
    expect(invoiceWords(20_000_000, 20_000_000, 20_000_000)).toBeNull();
    expect(invoiceWords(20_000_000, 20_020_000, 20_020_000)).toBe("The payer pays 20,020 sat");
    expect(invoiceWords(20_000_000, 20_000_000, 19_900_000)).toBe("You get 19,900 sat, the provider's fee taken");
    expect(invoiceWords(20_000_000, 20_020_000, 19_900_000)).toBe("The payer pays 20,020 sat\nYou get 19,900 sat, the provider's fee taken");
  });
});

describe("the glyph of Home's step (Home.kt)", () => {
  test("a vault for the guide and an offer, a key, Bitcoin's sign, a shield, one empty", () => {
    expect(stepIcon({ type: "fund" })).toBe("vault");
    expect(stepIcon({ type: "confirm" })).toBe("vault");
    expect(stepIcon({ type: "backup" })).toBe("key");
    expect(stepIcon({ type: "onchain", coin: 1, why: null })).toBe("bitcoin");
    expect(stepIcon({ type: "renew", hub: "h", blocks: 1 })).toBe("shield");
    expect(stepIcon({ type: "protect", hub: "h", missing: 1, first: false })).toBe("shieldOff");
  });
});
