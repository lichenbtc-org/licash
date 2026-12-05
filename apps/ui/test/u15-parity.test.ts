// U15: what the desktop took from Android's Words.kt `shown` and `protection`,
// Watch.kt `carriedOn`, Receive.kt `lightningOpen`.

import { describe, expect, test } from "bun:test";
import { protection } from "../src/everyday";
import { totalMsat, held } from "../src/home-logic";
import { lightningOpen, NO_LIGHTNING, NOT_LICASH } from "../src/receive-logic";
import { carriedOn, shownContract } from "../src/vault-logic";
import { balance, contract, recovery } from "./fixtures";
import type { Contract } from "../src/types";

const at = (state: Contract["state"], created_at = 1_000_000): Contract => ({ ...contract, state, created_at });

describe("vaults shown outside advanced mode (Words.kt shown)", () => {
  const now = 1_000_000 + 3_600;
  test("not once ended", () => {
    expect(shownContract(at({ type: "closed" }), now)).toBe(false);
  });
  test("failed ones for a day", () => {
    expect(shownContract(at({ type: "failed", reason: "x" }), now)).toBe(true);
    expect(shownContract(at({ type: "failed", reason: "x" }), 1_000_000 + 86_400)).toBe(false);
  });
  test("the rest always", () => {
    for (const type of ["opening", "confirming", "protecting", "ending"] as const) expect(shownContract(at({ type }), now)).toBe(true);
  });
  test("a forced close is carried on until done or lost", () => {
    expect(carriedOn({ ...recovery, stage: "requested" })).toBe(true);
    expect(carriedOn({ ...recovery, stage: "done" })).toBe(false);
    expect(carriedOn({ ...recovery, stage: "lost" })).toBe(false);
  });
});

describe("what Money and Home say of the balance (Words.kt protection, Format.kt total)", () => {
  const b = { ...balance, notes_msat: 10_000_000, notes_pending_msat: 1_000_000, covered_msat: 4_000_000, onchain: 5, moving: 1, opening: 3, reserved: 2 };
  test("both count what is on Bitcoin, being added or opening, and the reserves", () => {
    expect(protection(b).total).toBe(totalMsat(b));
    expect(totalMsat(b)).toBe(11_000_000 + (5 + 1 + 3 + 2) * 1000);
  });
  test("both say the same is protected and not", () => {
    expect(protection(b).protected).toBe(held(b).protected);
    expect(protection(b).open).toBe(held(b).open);
  });
  test("what covers more than is held leaves none on credit", () => {
    const over = { ...b, covered_msat: 50_000_000 };
    expect(protection(over).open).toBe(0);
    expect(protection(over).open).toBe(held(over).open);
  });
});

describe("Lightning on Receive (Receive.kt lightningOpen)", () => {
  test("open while unknown, so a tap asks the amount at once; closed once no provider takes it", () => {
    expect(lightningOpen(null)).toBe(true);
    expect(lightningOpen(true)).toBe(true);
    expect(lightningOpen(false)).toBe(false);
  });
  test("in Android's words", () => {
    expect(NO_LIGHTNING).toBe("No provider takes Lightning now");
    expect(NOT_LICASH).toBe("Not a Licash file: it holds no payment.");
  });
});
