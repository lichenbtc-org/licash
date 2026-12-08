import { describe, expect, test } from "bun:test";
import { breakdown, feeParts, highFee, invoiceFee, payoutFee, relativeFee, setupCost, usualFeeMsat } from "../src/fees";
import { BEARER_NOTE, FIXED_PART, TO_SOMEONE, arrives, bitcoinLink, btc, explorerAddressLink, explorerLink, sendIntent, sendSub, isLicashCode, shortAddress, shortCode, takes, takesWords } from "../src/send-logic";
import { invoiceQuote, payout } from "./fixtures";
import type { LnurlPay } from "../src/types";

describe("fee parts", () => {
  test("none unless they add up to the whole fee, those of 0 left out", () => {
    expect(feeParts(30, [["Hub", 10], ["Provider", 20], ["Network", 0]])).toEqual([["Hub", 10], ["Provider", 20]]);
    expect(feeParts(30, [["Hub", 10], ["Provider", 10]])).toEqual([]);
    expect(feeParts(0, [["Hub", 0]])).toEqual([]);
  });

  test("a payout's fee is split when its parts add up, as quoted", () => {
    const split = payoutFee(100_000_000, 6_000, 1_000, 2_000, 3_000, true);
    expect(split.components).toEqual([["Hub", 1_000], ["Payout provider", 2_000], ["Bitcoin network", 3_000]]);
    expect(split.explanation).toBe("The payout provider's fee includes the miners of its own coin.");
    const unknown = payoutFee(100_000_000, 6_000, 1_000, 2_000, 0, false);
    expect(unknown.components).toEqual([]);
    expect(unknown.explanation).toContain("Recorded cost only");
  });

  test("an invoice's fee is the hub's lock and the provider's", () => {
    const q = { ...invoiceQuote, fee_msat: 3_000, provider: { ...invoiceQuote.provider, lock_fee_msat: 1_000, fee_msat: 2_000 } };
    expect(invoiceFee(q).components).toEqual([["Hub", 1_000], ["Swap provider", 2_000]]);
    expect(invoiceFee({ ...q, fee_msat: 9_000 }).components).toEqual([]);
  });

  test("a vault's setup cost is said in msat of its sat", () => {
    const cost = setupCost(100_000, 2_500);
    expect([cost.amount, cost.fee, cost.title, cost.totalLabel, cost.amountLabel]).toEqual([100_000_000, 2_500_000, "Setup cost", "Total cost", "Maximum payout"]);
    expect(breakdown(1, 2).title).toBe("Fee breakdown");
  });

  test("the relative fee rounds up to a msat", () => {
    expect(relativeFee(1_001, 1_000)).toBe(2);
    expect(relativeFee(1_000_000, 1_000)).toBe(1_000);
  });
});

describe("a high fee", () => {
  test("the usual one is 100 sat and 1%", () => {
    expect(usualFeeMsat(10_000_000)).toBe(100_000 + 100_000);
    expect(usualFeeMsat(1)).toBe(100_001);
  });

  test("is said above the usual, never at or below it", () => {
    const usual = usualFeeMsat(10_000_000);
    expect(highFee(usual, 10_000_000, usual)).toBeNull();
    expect(highFee(usual + 1, 10_000_000, usual)).toBe("High fee: 2% of the amount, more than the usual 200 sat. Pay only if that's fine with you.");
  });
});

describe("what opens Send", () => {
  test("a plain Send has no sub-page, and any other sub-page is plain", () => {
    expect(sendSub({})).toBeUndefined();
    expect(sendIntent(undefined)).toEqual({});
    expect(sendIntent("other")).toEqual({});
  });

  test("a cash-out and a link round-trip, awkward characters kept", () => {
    const link = bitcoinLink("bc1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh", 5_000 + FIXED_PART);
    const intent = { cashOut: "http://hub.onion:8080/a?b=c&d", amount: 21_000, link, own: "bc1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh" };
    expect(sendIntent(sendSub(intent))).toEqual(intent);
    expect(sendIntent(sendSub({ cashOut: "x", amount: 0 })).amount).toBeUndefined();
  });
});

describe("words and links", () => {
  test("bitcoin as a payment link says it", () => {
    expect(btc(33_000)).toBe("0.00033000");
    expect(bitcoinLink("bc1qa", 1_000)).toBe("bitcoin:bc1qa?amount=0.00001000");
  });

  test("a long address keeps its ends", () => {
    expect(shortAddress("bc1qshort")).toBe("bc1qshort");
    expect(shortAddress("bc1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh")).toBe("bc1qxy2kgd…fjhx0wlh");
  });

  test("a Licash code is shown by the prefix, the wallet's own characters and its checksum's end", () => {
    const body = "tlicash1qqqqsqpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqsabcdefgh";
    const short = "tlicash1…sqpqyq…cdefgh";
    expect(shortCode(`licash:${body}`)).toBe(short);
    expect(shortCode(` licash:${body}?amount=5000 `)).toBe(short);
    expect(shortCode(`LICASH:${body.toUpperCase()}`)).toBe(short);
    expect(shortCode(body)).toBe(short);
    expect(isLicashCode(`licash:${body}`)).toBe(true);
    expect(isLicashCode("bc1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh")).toBe(false);
  });

  test("codes differing only in the wallet's address are shown differently", () => {
    // The prefix, version, network byte and key prefix are the same in all wallets of a network.
    const mine = "tlicash1qqqqk3x9mwq7rrest0123456789acdefghjklqpzry9";
    const theirs = "tlicash1qqqqf8d2hv5ctrest0123456789acdefghjklqpzry9";
    expect(shortCode(mine)).not.toBe(shortCode(theirs));
    expect(shortCode(mine)).toBe("tlicash1…k3x9mw…qpzry9");
    expect(shortCode(theirs)).toBe("tlicash1…f8d2hv…qpzry9");
    expect(shortCode(mine.slice(1))).toBe("licash1…k3x9mw…qpzry9");
  });

  test("the first step has a mode for paying someone and one for bearer notes (Send.kt TO_SOMEONE, BEARER_NOTE)", () => {
    expect([TO_SOMEONE, BEARER_NOTE]).toEqual(["To someone", "Bearer note"]);
  });

  test("a bitcoin address or a short text keeps its two ends", () => {
    expect(shortCode("bitcoin:bc1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh?amount=1")).toBe("bc1qxy2kgd…fjhx0wlh");
    expect(shortCode("licash1qq")).toBe("licash1qq");
  });

  test("a payout arrives after its depth, one block more", () => {
    expect(arrives(1, 600)).toBe("about 20 min");
    expect(arrives(0, 30)).toBe("about 1 min");
    expect(payout.depth).toBeGreaterThanOrEqual(0);
  });

  test("a service takes an amount within its limits only", () => {
    const pay = { payee: "a@b.c", min_msat: 1_000_000, max_msat: 5_000_000, description: null, callback: "", metadata: "" } satisfies LnurlPay;
    expect(takes(pay, 1_000_000)).toBe(true);
    expect(takes(pay, 5_000_001)).toBe(false);
    expect(takes(pay, null)).toBe(false);
    expect(takesWords(pay)).toBe("From 1,000 sat to 5,000 sat");
  });

  test("the explorer is the network's, none for regtest", () => {
    expect(explorerLink("bitcoin", "ab")).toBe("https://mempool.space/tx/ab");
    expect(explorerLink("signet", "ab")).toBe("https://mempool.space/signet/tx/ab");
    expect(explorerLink("mutinynet", "ab")).toBe("https://mutinynet.com/tx/ab");
    expect(explorerLink("regtest", "ab")).toBeNull();
    expect(explorerLink(null, "ab")).toBeNull();
    expect(explorerAddressLink("mutinynet", "tb1q")).toBe("https://mutinynet.com/address/tb1q");
  });
});
