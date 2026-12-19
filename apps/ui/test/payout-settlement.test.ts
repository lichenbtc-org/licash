// A finished payout's numbers against its quote: confirmed ones, reduced by a rise of the mining fee, or only the quote (details.tsx `payoutSettlement`).

import { describe, expect, test } from "bun:test";
import { payoutSettlement, reducedWords, statusOf } from "../src/details";
import { payoutFee } from "../src/fees";
import type { Activity, Details, PayoutSteps } from "../src/types";
import { history } from "./fixtures";

type Payout = Extract<Details, { type: "payout" }>;
const steps = (over: Partial<PayoutSteps> = {}): PayoutSteps => ({ lock: "locked", lock_expiry: null, timeout: null, claim_by: null, coin: "ab", coin_height: null, claim: "cd", claim_height: null, depth: 1, tip: 0, ...over });
const payout = (state: Activity["state"], amount_msat: number, fee_msat: number): Activity => ({ ...history[0]!, kind: "payout", state, amount_msat, fee_msat });
const details = (more: Partial<Payout> = {}): Payout => ({
  type: "payout",
  hub: "h",
  provider: "p",
  address: "a",
  coin: "ab",
  claim: "cd",
  failure: null,
  progress: steps(),
  provider_fee_msat: 100_000,
  claim_fee: 150,
  lock_fee_msat: 1_000,
  ...more,
});

describe("a confirmed payout", () => {
  test("paid as quoted says nothing of a reduction", () => {
    const s = payoutSettlement(payout("done", 60_000_000, 251_000), details({ settlement_known: true, quoted_amount: 60_000, quoted_claim_fee: 150 }));
    expect(s).toEqual({ quoted: false, reducedMsat: 0, quotedAmount: 60_000, quotedClaimFee: 150 });
  });
  test("paid less after the mining fee rose keeps the quote and the reduction", () => {
    const s = payoutSettlement(payout("done", 59_900_000, 351_000), details({ settlement_known: true, quoted_amount: 60_000, quoted_claim_fee: 150, claim_fee: 250 }))!;
    expect(s.quoted).toBe(false);
    expect(s.reducedMsat).toBe(100_000);
    expect(reducedWords(s, 250)).toBe("The mining fee rose after the quote, so 100 sat less was sent than quoted. Mining fee: 150 sat quoted, 250 sat paid.");
  });
  test("without a quoted claim fee, the words leave it out", () => {
    const s = payoutSettlement(payout("done", 59_900_000, 351_000), details({ settlement_known: true, quoted_amount: 60_000 }))!;
    expect(reducedWords(s, 250)).toBe("The mining fee rose after the quote, so 100 sat less was sent than quoted.");
  });
  test("paid more than quoted is not a reduction", () => {
    expect(payoutSettlement(payout("done", 60_100_000, 251_000), details({ settlement_known: true, quoted_amount: 60_000 }))!.reducedMsat).toBe(0);
  });
  test("an older host without a quote has no reduction", () => {
    expect(payoutSettlement(payout("done", 59_900_000, 251_000), details({ settlement_known: true }))).toEqual({ quoted: false, reducedMsat: 0, quotedAmount: null, quotedClaimFee: null });
  });
});

describe("a payout whose settlement is not known", () => {
  test("unknown or missing marks its numbers as quoted", () => {
    expect(payoutSettlement(payout("done", 60_000_000, 251_000), details({ settlement_known: false, quoted_amount: 60_000 }))?.quoted).toBe(true);
    expect(payoutSettlement(payout("done", 60_000_000, 251_000), details())?.quoted).toBe(true);
  });
  test("never says it was reduced, whatever the quote", () => {
    expect(payoutSettlement(payout("done", 59_000_000, 251_000), details({ quoted_amount: 60_000 }))?.reducedMsat).toBe(0);
  });
});

describe("a payout not done is left as it was", () => {
  test("pending or failed has no settlement, known or not", () => {
    for (const state of ["pending", "failed"] as const) {
      expect(payoutSettlement(payout(state, 60_000_000, 251_000), details({ settlement_known: true, quoted_amount: 70_000 }))).toBeNull();
      expect(payoutSettlement(payout(state, 60_000_000, 251_000), details())).toBeNull();
    }
  });
  test("its status is as before", () => {
    expect(statusOf(payout("done", 60_000_000, 251_000), false, details())).toBe("Arrived");
    expect(statusOf(payout("pending", 60_000_000, 251_000), false, details({ progress: steps({ claim: null }) }))).toBe("On its way");
  });
  test("a failed one whose lock its hub refused says its money stays set aside", () => {
    const failed = { ...payout("failed", 60_000_000, 0), detail: "refused" };
    expect(statusOf(failed, false, details({ progress: steps({ lock: "refused" }) }))).toBe("refused. Your money stays set aside until it is recovered.");
  });
});

describe("the fee is not counted twice", () => {
  test("the claim fee is a part of the fee, which stays the recorded one", () => {
    const fee = payoutFee(60_000_000, 251_000, 1_000, 100_000, 150_000, false);
    expect(fee.fee).toBe(251_000);
    expect(fee.components.reduce((n, [, part]) => n + part, 0)).toBe(251_000);
  });
  test("as quoted, it says the provider's fee has the miners of its coin, not as recorded", () => {
    const fee = payoutFee(60_000_000, 251_000, 1_000, 100_000, 150_000, true);
    expect(fee.explanation).not.toContain("As recorded");
    expect(fee.fee).toBe(251_000);
  });
});
