// U14: the vault sheets and pages as Android has them (Protect.kt, MoneyHub.kt,
// Words.kt `atBlock`), the bridges' imported notes (Bridges.kt), and the hub's
// vaults as the host sends them.

import { describe, expect, test } from "bun:test";
import { importedSays, importedWords } from "../src/settings-apps";
import { atBlock, blockDay, paidWaits } from "../src/vault-logic";
import { importedNotes, importSources } from "./fixtures";

describe("a timelock's block, in advanced mode (Words.kt atBlock)", () => {
  const now = new Date(2026, 11, 5, 12, 0).getTime() / 1000;
  test("the block alone while the chain's height is not known", () => {
    expect(atBlock(912_345, 0, 600, now)).toBe("Block 912,345");
  });
  test("once reached, passed", () => {
    expect(atBlock(912_345, 912_345, 600, now)).toBe("Block 912,345 · passed");
    expect(atBlock(912_000, 912_345, 600, now)).toBe("Block 912,000 · passed");
  });
  test("else about when, and in how long", () => {
    // 864 blocks of ten minutes: six days, Dec 11 at noon.
    expect(atBlock(912_864, 912_000, 600, now)).toBe("Block 912,864 · about Dec 11, 12:00 PM · in 6 days");
    // Of another year, its year said.
    expect(atBlock(912_000 + 52_560, 912_000, 600, now)).toContain("2027");
  });
});

describe("a timelock's day, for everyone (Words.kt blockDay)", () => {
  const now = new Date(2026, 11, 5, 12, 0).getTime() / 1000;
  test("the date alone, with its year once another", () => {
    expect(blockDay(912_864, 912_000, 600, now)).toBe("Dec 11");
    expect(blockDay(912_000 + 52_560, 912_000, 600, now)).toBe("Dec 5, 2027");
  });
  test("none while the height is not known or once reached", () => {
    expect(blockDay(912_345, 0, 600, now)).toBeNull();
    expect(blockDay(912_345, 912_345, 600, now)).toBeNull();
    expect(blockDay(912_000, 912_345, 600, now)).toBeNull();
  });
});

describe("a vault paid for with notes waits for its coin (Protect.kt paidWaits)", () => {
  test("in Android's words", () => {
    expect(paidWaits(50_000)).toBe("Paid with notes: set up once its coin of 50,000 sat is onchain");
  });
});

describe("notes imported from a bridge's operator (Bridges.kt)", () => {
  test("what an import came to, in words", () => {
    expect(importedWords(importedNotes)).toBe("3 notes worth 7 sat imported, 1 imported before");
    expect(importedWords({ ...importedNotes, locks: 2, locked_msat: 5_000, unknown: 4, known: 0 })).toBe(
      "3 notes worth 7 sat imported, and 2 stuck payments worth 5 sat, claimable once expired, 4 of a hub you don't use left out",
    );
  });
  test("what a source holds, in a line", () => {
    expect(importedSays(importSources[0]!)).toBe("3 notes, 7 sat");
    expect(importedSays({ ...importSources[0]!, locks: 1, locked_msat: 2_000, claimed: 2 })).toBe("3 notes, 7 sat, 1 stuck payments, 2 sat, 2 claimed");
  });
});
