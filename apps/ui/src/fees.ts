// What a fee is made of, as Android's Fees.kt tells it: its parts by who
// gets them, as quoted or recorded, never inferred from current terms. All
// in msat as notes count, but a contract's setup cost, which comes in sat.
// Pure: the sheet that shows it is in fees.tsx.

import { msat, percent, share } from "./format";
import type { InvoiceQuote, Rate } from "./types";

export interface FeeBreakdown {
  amount: number;
  fee: number;
  components: [string, number][];
  rate: Rate | null;
  explanation: string;
  title: string;
  totalLabel: string;
  amountLabel: string;
}

const NOT_SUPPLIED = "This total includes the quoted costs. Separate hub, provider and miner charges were not supplied.";

/** A fee `fee` on `amount` with what is known of it. */
export function breakdown(amount: number, fee: number, more: Partial<FeeBreakdown> = {}): FeeBreakdown {
  return {
    amount,
    fee,
    components: [],
    rate: null,
    explanation: NOT_SUPPLIED,
    title: "Fee breakdown",
    totalLabel: "Total fee",
    amountLabel: "Amount",
    ...more,
  };
}

export const recordedFee = (amount: number, fee: number, components: [string, number][] = []): FeeBreakdown =>
  breakdown(amount, fee, {
    components,
    explanation: "Recorded cost only. Base/rate terms and any further recipient split were not saved. A pending or refunded cost may not be final.",
  });

/** A contract's setup `cost` for covering up to `amount`, both in sat on Bitcoin. */
export const setupCost = (amount: number, cost: number): FeeBreakdown =>
  breakdown(amount * 1000, cost * 1000, {
    explanation:
      "Setup cost relative to the maximum payout, not a payment fee. A separate hub-fee and reserve split is not supplied here; reserves may return during recovery.",
    title: "Setup cost",
    totalLabel: "Total cost",
    amountLabel: "Maximum payout",
  });

/**
 * A fee's parts by who gets them: those of 0 left out, and none at all
 * unless they add up to the whole fee.
 */
export function feeParts(fee: number, parts: [string, number][]): [string, number][] {
  const shown = parts.filter(([, part]) => part > 0);
  const sum = shown.reduce((total, [, part]) => total + part, 0);
  return shown.length && sum === fee ? shown : [];
}

/**
 * A payout's fee: the hub's on the lock, the payout provider's (its coin's
 * miners in it) and the claim's miners; `quoted`, before it is made.
 */
export function payoutFee(amount: number, fee: number, hub: number, provider: number, network: number, quoted: boolean): FeeBreakdown {
  const parts = feeParts(fee, [
    ["Hub", hub],
    ["Payout provider", provider],
    ["Bitcoin network", network],
  ]);
  const provided = "The payout provider's fee includes the miners of its own coin.";
  if (!parts.length) return quoted ? breakdown(amount, fee) : recordedFee(amount, fee);
  return breakdown(amount, fee, { components: parts, explanation: quoted ? provided : `As recorded. ${provided} Base and rate terms were not saved.` });
}

/** A Lightning invoice's fee as quoted: the hub's on the lock and the swap provider's, Lightning routing in it. */
export function invoiceFee(quote: InvoiceQuote): FeeBreakdown {
  const p = quote.provider;
  const parts = feeParts(quote.fee_msat, [
    ["Hub", p.lock_fee_msat],
    ["Swap provider", p.fee_msat],
  ]);
  return parts.length
    ? breakdown(quote.amount_msat, quote.fee_msat, { components: parts, explanation: "The swap provider's fee includes Lightning routing." })
    : breakdown(quote.amount_msat, quote.fee_msat);
}

/** A move's fee as recorded: the hub's on the lock and the swap provider's. */
export function swapFee(amount: number, fee: number, hub: number, provider: number): FeeBreakdown {
  const parts = feeParts(fee, [
    ["Hub", hub],
    ["Swap provider", provider],
  ]);
  return parts.length ? breakdown(amount, fee, { components: parts, explanation: "As recorded. Base and rate terms were not saved." }) : recordedFee(amount, fee);
}

/**
 * What a swap usually costs on `amount`: 100 sat and 1%, rounded up to a
 * msat (the core's `SwapLimits::usual`, which the view has no call for).
 */
export const usualFeeMsat = (amount: number): number => 100_000 + Math.ceil(amount / 100);

/**
 * Said before paying a provider's `fee` on `amount` above the `usual` one:
 * paid if the person agrees, never refused for it. None at or below it.
 */
export function highFee(fee: number, amount: number, usual: number): string | null {
  if (fee <= usual) return null;
  return `High fee: ${share(fee, amount)} of the amount, more than the usual ${msat(usual)}. Pay only if that's fine with you.`;
}

/** The relative part of a fee: `ppm` of `amount`, rounded up to a msat. */
export const relativeFee = (amount: number, ppm: number): number => Math.ceil((amount * ppm) / 1_000_000);

/** What the hub's interest is for, said behind the (i) of a vault's cost. */
export const INTEREST_MEANS =
  "To protect your balance at a hub, the hub locks its own bitcoin onchain beside yours, for as long as the contract lasts: if the hub ever stops, the app claims what you hold there from it. Interest pays the hub for locking it. Part of the cover can be your own coin instead, which costs less and joins your balance once confirmed.";

/** What a hub's raised fees mean for paying there (Words.kt `RAISED_MEANS`). */
export const RAISED_MEANS = "This hub raised its fees since your contract there opened. Nothing is paid there until you approve them.";

/** What the reserve is, said behind its (i). */
export const RESERVE_MEANS =
  "The reserve is yours, not a fee, and counts in your balance. It stays in the contract until it ends, so it can't be spent before: it pays the Bitcoin fees if you ever recover your money without the hub. When the contract ends, it is yours to spend again.";

/** What a sheet of a fee says of its rate: the base, the rate and the relative part. */
export function rateLines(fee: FeeBreakdown): [string, string][] {
  const rate = fee.rate;
  if (!rate) return [];
  return [
    ["Base fee", msat(rate.base_msat)],
    ["Rate", percent(rate.ppm)],
    [`${percent(rate.ppm)} × ${msat(fee.amount)}`, msat(relativeFee(fee.amount, rate.ppm))],
  ];
}
