// A payout to be claimed before a block, warned of as it nears (Watch.kt `nearing`, Engine.kt `warned`).

import { describe, expect, test } from "bun:test";
import { WARN_BLOCKS, nearing, stillWarned, warningText } from "../src/payout-warnings";
import type { Activity, Details, PayoutSteps } from "../src/types";

const line = (id: string, over: Partial<Activity> = {}): Activity => ({ id, kind: "payout", amount_msat: 1_000_000, fee_msat: 0, state: "pending", at: 0, ...over }) as Activity;
const steps = (over: Partial<PayoutSteps> = {}): PayoutSteps => ({ lock: "locked", lock_expiry: null, timeout: null, claim_by: 1000, coin: "ab", coin_height: null, claim: null, claim_height: null, depth: 1, tip: 900, ...over });
const payout = (over: Partial<PayoutSteps> = {}): Details => ({ type: "payout", hub: "h", provider: "p", address: "a", coin: "ab", claim: null, failure: null, progress: steps(over), provider_fee_msat: 0, claim_fee: 0, lock_fee_msat: 0 });
const detailsOf = (entries: [string, Details][]) => new Map(entries);

describe("which payouts are nearing their deadline", () => {
  test("the coin sent, not claimed, within the warning of the block: that block", () => {
    const history = [line("p1")];
    const details = detailsOf([["payout:p1", payout({ claim_by: 1000, tip: 1000 - WARN_BLOCKS })]]);
    expect([...nearing(history, details, 0)]).toEqual([["payout:p1", 1000]]);
  });
  test("one block farther is not yet", () => {
    expect(nearing([line("p1")], detailsOf([["payout:p1", payout({ tip: 1000 - WARN_BLOCKS - 1 })]]), 0).size).toBe(0);
  });
  test("the chain's own height counts if it is the later", () => {
    const details = detailsOf([["payout:p1", payout({ tip: 900 })]]);
    expect(nearing([line("p1")], details, 0).size).toBe(0);
    expect(nearing([line("p1")], details, 995).size).toBe(1);
  });
  test("no coin yet, or already claimed, or no deadline, is none", () => {
    for (const over of [{ coin: null, tip: 999 }, { claim: "cd", tip: 999 }, { claim_by: null, tip: 999 }]) {
      expect(nearing([line("p1")], detailsOf([["payout:p1", payout(over)]]), 0).size).toBe(0);
    }
  });
  test("only payouts under way, and only those whose details are of a payout", () => {
    const details = detailsOf([
      ["payout:p1", payout({ tip: 999 })],
      ["payout:p2", payout({ tip: 999 })],
      ["lightning:l1", { type: "notes", hub: "h" }],
    ]);
    const history = [line("p1", { state: "done" }), line("p2"), line("l1", { kind: "lightning" }), line("p3")];
    expect([...nearing(history, details, 0).keys()]).toEqual(["payout:p2"]);
  });
});

describe("what is said", () => {
  test("Android's words where the app claims it once open", () => {
    expect(warningText(2_500_100, true)).toBe("An onchain payment must be claimed by block 2,500,100, or it fails. Licash claims it once open with a connection.");
  });
  test("where it is not watching, what to do", () => {
    expect(warningText(1000, false)).toBe("An onchain payment must be claimed by block 1,000, or it fails. Open Licash with a connection to claim it.");
  });
});

describe("what is kept as warned", () => {
  test("only of payouts still under way, so a later payout is warned of again", () => {
    const warned = new Set(["payout:p1", "payout:p2"]);
    expect([...stillWarned(warned, [line("p1"), line("p2", { state: "done" })])]).toEqual(["payout:p1"]);
    expect(stillWarned(warned, []).size).toBe(0);
  });
});
